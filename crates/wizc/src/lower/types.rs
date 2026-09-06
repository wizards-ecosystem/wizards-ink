use super::*;

impl Lowerer<'_, '_, '_> {
    pub(super) fn lower_type_opt(
        &mut self,
        node: Option<NodeId>,
        fallback: Span,
    ) -> Result<TypeId, CompilerError> {
        match node {
            Some(node) => self.lower_type(node),
            None => self.alloc_type(TypeRefKind::Missing, fallback),
        }
    }

    pub(super) fn lower_type(&mut self, node: NodeId) -> Result<TypeId, CompilerError> {
        enum Step {
            Enter(NodeId),
            Finish(NodeId, usize),
        }
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        let mut values = Vec::new();
        let mut values_capacity = 0;
        self.meter.nodes(1)?;
        push(
            self.meter,
            &mut pending,
            &mut pending_capacity,
            Step::Enter(node),
        )?;
        while !pending.is_empty() {
            self.meter.work(1)?;
            let step = pending.pop().expect("a lowering continuation");
            match step {
                Step::Enter(node) => {
                    self.meter.nodes(1)?;
                    push(
                        self.meter,
                        &mut pending,
                        &mut pending_capacity,
                        Step::Finish(node, values.len()),
                    )?;
                    let parent = match self.kind(node)? {
                        N::PathType => self.node_of(node, N::TypeArgList)?,
                        N::TupleType | N::FnType | N::OptionalType => Some(node),
                        _ => None,
                    };
                    if let Some(parent) = parent {
                        let mut children = self.nodes(parent, is_type_kind)?;
                        if self.kind(node)? == N::OptionalType {
                            children.truncate(1);
                        }
                        for child in children.into_iter().rev() {
                            self.meter.work(1)?;
                            self.meter.nodes(1)?;
                            push(
                                self.meter,
                                &mut pending,
                                &mut pending_capacity,
                                Step::Enter(child),
                            )?;
                        }
                    }
                }
                Step::Finish(node, start) => {
                    let span = self.span(node)?;
                    let mut children = build::split(self.meter, &mut values, start)?;
                    let kind = match self.kind(node)? {
                        N::PathType => TypeRefKind::Path {
                            segments: self.idents(node)?,
                            args: children,
                        },
                        N::TupleType => TypeRefKind::Tuple(children),
                        N::OptionalType => TypeRefKind::Optional(match children.pop() {
                            Some(child) => child,
                            None => self.alloc_type(TypeRefKind::Missing, span)?,
                        }),
                        N::FnType => {
                            let ret = if self.has(node, T::Arrow)? {
                                children.pop()
                            } else {
                                None
                            };
                            let uses = self
                                .node_of(node, N::UsesClause)?
                                .map(|clause| self.uses_clause(clause))
                                .transpose()?;
                            TypeRefKind::Fn {
                                params: children,
                                ret,
                                uses,
                            }
                        }
                        _ => TypeRefKind::Missing,
                    };
                    let ty = self.alloc_type(kind, span)?;
                    push(self.meter, &mut values, &mut values_capacity, ty)?;
                }
            }
        }
        Ok(values.pop().expect("the root type was lowered"))
    }
}
