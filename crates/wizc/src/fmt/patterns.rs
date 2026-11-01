use crate::compiler_control::CompilerError;
use crate::syntax::kind::NodeKind as N;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::walk::{Emit, Flat};
use super::{Builder, SignificantChild};

impl Builder<'_> {
    pub(super) fn emit_pattern(&mut self, node: NodeId) -> Result<(), CompilerError> {
        match self.tree.kind(node) {
            N::PathPat => self.emit_path(node, Emit::Pattern),
            N::TuplePat => self.emit_tuple(node, Emit::Pattern),
            N::LiteralPat | N::RangePat | N::RestPat => self.flat(node, Flat::Flush(Emit::Expr)),
            N::OrPat => self.flat(node, Flat::OrPattern),
            N::PatArg => self.flat(node, Flat::Labeled(Emit::Pattern)),
            _ => self.emit_verbatim(node),
        }
    }

    pub(super) fn emit_path(&mut self, node: NodeId, emit: Emit) -> Result<(), CompilerError> {
        let mut parts = Buffer::new();
        let mut args = None;
        for child in self.significant_children(node)? {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => self.push_token(&mut parts, index)?,
                SignificantChild::Node(node) => args = Some(node),
            }
        }
        let head = self.arena.concat(parts)?;
        let Some(args) = args else {
            return self.complete(head);
        };
        self.later(move |this| {
            let list = this.take_doc()?;
            this.complete_concat([head, list])
        })?;
        self.emit_delimited(args, emit)
    }
}
