use super::types::Ty;

#[cfg(test)]
mod tests;

pub(crate) struct Candidate<'a> {
    pub index: usize,
    pub name: &'a str,
    pub ty: Ty,
    pub effects: &'a [String],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Exact,
    Refine,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub candidate: usize,
    pub text: String,
    pub kind: Kind,
}

pub(crate) struct HoleFits<'a> {
    expected: &'a Ty,
    allowed: &'a [String],
    enclosing: Option<&'a str>,
    exact: Vec<Choice>,
    refine: Vec<((usize, usize), Choice)>,
}

impl<'a> HoleFits<'a> {
    pub(crate) fn new(expected: &'a Ty, allowed: &'a [String], enclosing: Option<&'a str>) -> Self {
        Self {
            expected,
            allowed,
            enclosing,
            exact: Vec::new(),
            refine: Vec::new(),
        }
    }

    pub(crate) fn accepts(&self, name: &str, effects: &[String]) -> bool {
        self.enclosing != Some(name) && effects.iter().all(|effect| self.allowed.contains(effect))
    }

    pub(crate) fn consider(&mut self, candidate: Candidate<'_>) {
        if !self.accepts(candidate.name, candidate.effects) {
            return;
        }
        if shape_matches(&candidate.ty, self.expected) {
            self.exact.push(Choice {
                candidate: candidate.index,
                text: candidate.name.to_owned(),
                kind: Kind::Exact,
            });
            return;
        }
        if let Ty::Fn(params, ret) = &candidate.ty
            && params.len() <= 2
            && shape_matches(ret, self.expected)
        {
            let holes: Vec<&str> = params.iter().map(|_| "_").collect();
            self.refine.push((
                (params.len(), candidate.effects.len()),
                Choice {
                    candidate: candidate.index,
                    text: format!("{}({})", candidate.name, holes.join(", ")),
                    kind: Kind::Refine,
                },
            ));
        }
    }

    pub(crate) fn finish(mut self) -> Vec<Choice> {
        self.exact.sort_by(|a, b| a.text.cmp(&b.text));
        self.refine
            .sort_by(|a, b| (a.0, &a.1.text).cmp(&(b.0, &b.1.text)));
        self.exact
            .into_iter()
            .chain(self.refine.into_iter().map(|(_, choice)| choice))
            .take(20)
            .collect()
    }
}

fn shape_matches(candidate: &Ty, expected: &Ty) -> bool {
    let mut pending = vec![(candidate, expected)];
    while let Some((candidate, expected)) = pending.pop() {
        match (candidate, expected) {
            (Ty::Param(_), _) | (_, Ty::Param(_)) | (Ty::Error, _) | (_, Ty::Error) => {}
            (Ty::List(a), Ty::List(b))
            | (Ty::Set(a), Ty::Set(b))
            | (Ty::Deque(a), Ty::Deque(b))
            | (Ty::Heap(a), Ty::Heap(b))
            | (Ty::Task(a), Ty::Task(b))
            | (Ty::Chan(a), Ty::Chan(b)) => pending.push((a, b)),
            (Ty::Map(ak, av), Ty::Map(bk, bv)) => {
                pending.push((av, bv));
                pending.push((ak, bk));
            }
            (Ty::Tuple(a), Ty::Tuple(b)) if a.len() == b.len() => {
                pending.extend(a.iter().zip(b).rev());
            }
            (Ty::Fn(ap, ar), Ty::Fn(bp, br)) if ap.len() == bp.len() => {
                pending.push((ar, br));
                pending.extend(ap.iter().zip(bp).rev());
            }
            (Ty::Struct(a, aa), Ty::Struct(b, ba)) if a == b && aa.len() == ba.len() => {
                pending.extend(aa.iter().zip(ba).rev());
            }
            (Ty::Enum(a, aa), Ty::Enum(b, ba)) if a == b && aa.len() == ba.len() => {
                pending.extend(aa.iter().zip(ba).rev());
            }
            _ if candidate == expected => {}
            _ => return false,
        }
    }
    true
}
