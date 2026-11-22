use crate::compiler_control::CompilerError;
use crate::syntax::kind::NodeKind as N;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::walk::{Emit, Flat};
use super::{Builder, SignificantChild};

impl Builder<'_> {
    pub(super) fn emit_pattern(&mut self, node: NodeId) -> Result<(), CompilerError> {
        match self.tree.kind(node) {
            N::PathPat => self.emit_path(node, Emit::Pattern),
            N::TuplePat => self.emit_tuple(node, Emit::Pattern),
            N::LiteralPat | N::RangePat | N::RestPat => self.flat(node, Flat::Flush(Emit::Expr)),
            N::OrPat => self.or_next(
                self.significant_children(node)?.into_iter(),
                None,
                Buffer::new(),
            ),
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

    /// `A | B | C` flat when it fits, else one alternative a line, each `|` ending its line: a
    /// line that starts with `|` does not continue a pattern.
    fn or_next(
        &mut self,
        mut children: std::vec::IntoIter<SignificantChild>,
        mut head: Option<DocId>,
        mut rest: Buffer<DocId>,
    ) -> Result<(), CompilerError> {
        while let Some(child) = children.next() {
            self.budget.work(1)?;
            match child {
                SignificantChild::Token(index) => {
                    self.push_space(&mut rest)?;
                    self.push_token(&mut rest, index)?;
                    rest.push(self.budget, self.arena.line()?)?;
                }
                SignificantChild::Node(alternative) => {
                    self.later(move |this| {
                        let doc = this.take_doc()?;
                        match head {
                            None => head = Some(doc),
                            Some(_) => rest.push(this.budget, doc)?,
                        }
                        this.or_next(children, head, rest)
                    })?;
                    return self.emit(alternative, Emit::Pattern);
                }
            }
        }
        let head = match head {
            Some(head) => head,
            None => self.arena.nil()?,
        };
        let rest = self.arena.concat(rest)?;
        let rest = self.arena.indent(rest)?;
        let doc = self.concat([head, rest])?;
        let doc = self.arena.group(doc)?;
        self.complete(doc)
    }
}
