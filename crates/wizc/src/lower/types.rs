use NodeKind as N;
use TokenKind as T;

use crate::ast::{TypeId, TypeRefKind};
use crate::compiler_control::CompilerError;
use crate::syntax::kind::NodeKind;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::NodeId;
use wizir::span::Span;

use super::build::{push, split};
use super::{Lowerer, is_type_kind};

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
                    for child in self.type_children(node)?.into_iter().rev() {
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
                Step::Finish(node, start) => {
                    let span = self.span(node)?;
                    let children = split(self.meter, &mut values, start)?;
                    let kind = self.kind(node)?;
                    if kind == N::PathType {
                        self.refuse_empty_type_args(node)?;
                    }
                    let ty = if kind == N::TupleType
                        && let [element] = children[..]
                    {
                        self.refuse_one_tuple(node, span, "type")?;
                        element
                    } else {
                        let kind = self.type_ref_kind(kind, node, span, children)?;
                        self.alloc_type(kind, span)?
                    };
                    push(self.meter, &mut values, &mut values_capacity, ty)?;
                }
            }
        }
        Ok(values.pop().expect("the root type was lowered"))
    }

    /// `<>` after a type or a call's name: a list of no types says nothing a name alone does not.
    pub(super) fn refuse_empty_type_args(&mut self, node: NodeId) -> Result<(), CompilerError> {
        if let Some(list) = self.node_of(node, N::TypeArgList)?
            && self.nodes(list, |_| true)?.is_empty()
        {
            self.error(
                "type-arity",
                self.span(list)?,
                format_args!("`<>` holds no type: write the type arguments, or leave it out"),
            )?;
        }
        Ok(())
    }

    fn type_children(&self, node: NodeId) -> Result<Vec<NodeId>, CompilerError> {
        let parent = match self.kind(node)? {
            N::PathType => self.node_of(node, N::TypeArgList)?,
            N::TupleType | N::FnType | N::OptionalType => Some(node),
            _ => None,
        };
        let Some(parent) = parent else {
            return Ok(Vec::new());
        };
        let mut children = self.nodes(parent, is_type_kind)?;
        if self.kind(node)? == N::OptionalType {
            children.truncate(1);
        }
        Ok(children)
    }

    fn type_ref_kind(
        &mut self,
        kind: NodeKind,
        node: NodeId,
        span: Span,
        mut children: Vec<TypeId>,
    ) -> Result<TypeRefKind, CompilerError> {
        Ok(match kind {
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
                let return_type = if self.has(node, T::Arrow)? {
                    children.pop()
                } else {
                    None
                };
                let uses = self.uses_of(node)?;
                TypeRefKind::Fn {
                    params: children,
                    return_type,
                    uses,
                }
            }
            _ => TypeRefKind::Missing,
        })
    }
}
