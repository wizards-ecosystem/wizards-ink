use super::*;
use std::borrow::Cow;

enum TypeNode<'a> {
    Borrowed(&'a Ty),
    Owned(Ty),
}

enum TypeForm<'a> {
    Channel,
    Unknown,
    Elements(TypeNode<'a>),
    Map(TypeNode<'a>, TypeNode<'a>),
    Tuple(Vec<TypeNode<'a>>),
    Task(TypeNode<'a>),
    Struct(crate::check::types::StructId, Cow<'a, [Ty]>),
    Enum(crate::check::types::EnumId, Cow<'a, [Ty]>),
    Other,
}

impl<'a> TypeNode<'a> {
    fn form(self) -> TypeForm<'a> {
        match self {
            Self::Borrowed(ty) => match ty {
                Ty::Chan(_) => TypeForm::Channel,
                Ty::Param(_) | Ty::Var(_) | Ty::Error => TypeForm::Unknown,
                Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                    TypeForm::Elements(Self::Borrowed(inner))
                }
                Ty::Map(key, value) => TypeForm::Map(Self::Borrowed(key), Self::Borrowed(value)),
                Ty::Tuple(parts) => TypeForm::Tuple(parts.iter().map(Self::Borrowed).collect()),
                Ty::Task(inner) => TypeForm::Task(Self::Borrowed(inner)),
                Ty::Struct(id, args) => TypeForm::Struct(*id, Cow::Borrowed(args)),
                Ty::Enum(id, args) => TypeForm::Enum(*id, Cow::Borrowed(args)),
                _ => TypeForm::Other,
            },
            Self::Owned(mut ty) => match &mut ty {
                Ty::Chan(_) => TypeForm::Channel,
                Ty::Param(_) | Ty::Var(_) | Ty::Error => TypeForm::Unknown,
                Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                    TypeForm::Elements(Self::Owned(inner.take()))
                }
                Ty::Map(key, value) => {
                    TypeForm::Map(Self::Owned(key.take()), Self::Owned(value.take()))
                }
                Ty::Tuple(parts) => {
                    TypeForm::Tuple(std::mem::take(parts).into_iter().map(Self::Owned).collect())
                }
                Ty::Task(inner) => TypeForm::Task(Self::Owned(inner.take())),
                Ty::Struct(id, args) => TypeForm::Struct(*id, Cow::Owned(std::mem::take(args))),
                Ty::Enum(id, args) => TypeForm::Enum(*id, Cow::Owned(std::mem::take(args))),
                _ => TypeForm::Other,
            },
        }
    }
}

#[derive(Clone, Copy)]
enum Purpose {
    External(Site),
    Cleanup,
}

enum Step<'a> {
    Visit(TypeNode<'a>, Vec<Vec<u32>>),
    Child(TypeNode<'a>, Vec<Vec<u32>>, Vec<Projection>),
    Restore(usize),
    Leave(CleanupNominal),
}

#[derive(Default)]
struct Found {
    channels: ChannelValue,
    leaves: Vec<CleanupLeaf>,
}

fn child<'a>(
    ty: TypeNode<'a>,
    moved: &[Vec<u32>],
    index: u32,
    path: Vec<Projection>,
) -> Option<Step<'a>> {
    if moved.iter().any(|moved| moved.as_slice() == [index]) {
        return None;
    }
    let below = moved
        .iter()
        .filter(|moved| moved.first() == Some(&index) && moved.len() > 1)
        .map(|moved| moved[1..].to_vec())
        .collect();
    Some(Step::Child(ty, below, path))
}

impl Checker<'_> {
    pub(super) fn cleanup_leaves(&self, ty: &Ty, moved: &[Vec<u32>]) -> Vec<CleanupLeaf> {
        self.project_type(ty, moved, Purpose::Cleanup).leaves
    }

    pub(super) fn external_value(&self, ty: &Ty, site: Site) -> ChannelValue {
        self.project_type(ty, &[], Purpose::External(site)).channels
    }

    fn project_type(&self, ty: &Ty, moved: &[Vec<u32>], purpose: Purpose) -> Found {
        let mut found = Found::default();
        let mut path = Vec::new();
        let mut active = HashSet::new();
        let mut pending = vec![Step::Visit(TypeNode::Borrowed(ty), moved.to_vec())];
        while let Some(step) = pending.pop() {
            let (node, moved) = match step {
                Step::Visit(node, moved) => (node, moved),
                Step::Child(node, moved, parts) => {
                    pending.push(Step::Restore(path.len()));
                    path.extend(parts);
                    (node, moved)
                }
                Step::Restore(length) => {
                    path.truncate(length);
                    continue;
                }
                Step::Leave(nominal) => {
                    active.remove(&nominal);
                    continue;
                }
            };
            if moved.iter().any(Vec::is_empty) {
                continue;
            }
            match node.form() {
                TypeForm::Channel => {
                    if let Purpose::External(site) = purpose {
                        found.channels.insert_known(
                            path.clone(),
                            ChannelId::External {
                                site,
                                path: path.clone(),
                            },
                        );
                    }
                }
                TypeForm::Unknown => {
                    if matches!(purpose, Purpose::External(_)) {
                        found.channels.insert_unknown(path.clone());
                    }
                }
                TypeForm::Elements(inner) => pending.push(Step::Child(
                    inner,
                    Vec::new(),
                    vec![Projection::Element(IndexKey::Any)],
                )),
                TypeForm::Map(key, value) => {
                    pending.push(Step::Child(
                        value,
                        Vec::new(),
                        vec![Projection::Element(IndexKey::Any)],
                    ));
                    pending.push(Step::Child(
                        key,
                        Vec::new(),
                        vec![Projection::MapKey(IndexKey::Any)],
                    ));
                }
                TypeForm::Tuple(parts) => {
                    for (index, part) in parts.into_iter().enumerate().rev() {
                        if let Some(step) = child(
                            part,
                            &moved,
                            index as u32,
                            vec![Projection::Field(index as u32)],
                        ) {
                            pending.push(step);
                        }
                    }
                }
                TypeForm::Task(inner) => {
                    if matches!(purpose, Purpose::External(_)) {
                        pending.push(Step::Child(inner, Vec::new(), vec![Projection::TaskResult]));
                    }
                }
                TypeForm::Struct(id, args) => {
                    let info = self.world.struct_info(id);
                    if matches!(purpose, Purpose::Cleanup) && info.is_resource {
                        if let Some(close) = info.close {
                            found.leaves.push(CleanupLeaf {
                                close,
                                path: path.clone(),
                                ty: Ty::Struct(id, args.into_owned()),
                                imprecise: false,
                            });
                        }
                        continue;
                    }
                    let nominal = CleanupNominal::Struct(id.0);
                    if !active.insert(nominal) {
                        self.recursive_shape(
                            &Ty::Struct(id, args.into_owned()),
                            &path,
                            purpose,
                            &mut found,
                        );
                        continue;
                    }
                    pending.push(Step::Leave(nominal));
                    for (index, (_, field)) in info.fields.iter().enumerate().rev() {
                        if let Some(step) = child(
                            TypeNode::Owned(field.instantiate(&args)),
                            &moved,
                            index as u32,
                            vec![Projection::Field(index as u32)],
                        ) {
                            pending.push(step);
                        }
                    }
                }
                TypeForm::Enum(id, args) => {
                    let nominal = CleanupNominal::Enum(id.0);
                    if !active.insert(nominal) {
                        self.recursive_shape(
                            &Ty::Enum(id, args.into_owned()),
                            &path,
                            purpose,
                            &mut found,
                        );
                        continue;
                    }
                    pending.push(Step::Leave(nominal));
                    for (variant, (_, payload)) in
                        self.world.enum_info(id).variants.iter().enumerate().rev()
                    {
                        for (index, field) in payload.iter().enumerate().rev() {
                            if let Some(step) = child(
                                TypeNode::Owned(field.instantiate(&args)),
                                &moved,
                                index as u32,
                                vec![
                                    Projection::Variant(variant as u32),
                                    Projection::Field(index as u32),
                                ],
                            ) {
                                pending.push(step);
                            }
                        }
                    }
                }
                TypeForm::Other => {}
            }
        }
        found
    }

    fn recursive_shape(&self, ty: &Ty, path: &[Projection], purpose: Purpose, found: &mut Found) {
        match purpose {
            Purpose::Cleanup => {
                for close in self.world.cleanup_fns(ty) {
                    found.leaves.push(CleanupLeaf {
                        close,
                        path: path.to_vec(),
                        ty: Ty::Error,
                        imprecise: true,
                    });
                }
            }
            Purpose::External(_) => {
                if self.ty_may_hold_channel(ty) {
                    found.channels.insert_unknown(path.to_vec());
                }
            }
        }
    }
}
