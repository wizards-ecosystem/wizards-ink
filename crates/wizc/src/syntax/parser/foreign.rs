use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::syntax::kind::NodeKind;
use crate::syntax::kind::NodeKind::{
    ClauseWord, ForeignClause, ForeignItem, ForeignMember, MemberClause,
};
use crate::syntax::token::TokenKind;

use super::driver::Rule;
use super::{Parser, T};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Boundary {
    Binding,
    Component,
}

/// The clauses of a binding function, which the contract requires one each of.
pub(crate) const FN_CLAUSES: [&str; 4] = ["symbol", "returns", "callbacks", "reentrancy"];

impl<M: Budget> Parser<'_, '_, M> {
    /// `binding name from "..."` or `component name from "..."`, the only places either word is spent.
    pub(super) fn foreign_head(&self, after_pub: usize) -> Result<Option<Boundary>, CompilerError> {
        let boundary = match (self.nth(after_pub)?, self.text_at(after_pub)?) {
            (T::Ident, "binding") => Boundary::Binding,
            (T::Reserved, "component") => Boundary::Component,
            _ => return Ok(None),
        };
        let named = self.nth(after_pub + 1)? == T::Ident;
        let from = self.nth(after_pub + 2)? == T::Ident && self.text_at(after_pub + 2)? == "from";
        Ok((named && from).then_some(boundary))
    }

    pub(super) fn foreign_item(&mut self, boundary: Boundary) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.eat(T::Pub)?;
        self.advance()?;
        self.expect(T::Ident)?;
        self.advance()?;
        if self.at(T::StringOpen)? {
            self.string_expr()?;
        } else {
            self.error_here(
                "expected",
                format_args!("expected the library or artifact as a string after `from`"),
            )?;
        }
        self.expect(T::LBrace)?;
        loop {
            self.skip_newlines()?;
            if self.at(T::RBrace)? || self.at_eof()? {
                break;
            }
            match (boundary, self.nth(0)?) {
                (Boundary::Binding, T::Fn) => {
                    self.foreign_member()?;
                    while self.at_function_clause()? {
                        self.skip_newlines()?;
                        if self.at(T::Uses)? {
                            self.uses_clause()?;
                        } else {
                            self.foreign_clause(MemberClause)?;
                        }
                    }
                }
                (Boundary::Component, T::Fn | T::Import | T::Resource) => self.foreign_member()?,
                (_, T::Uses) => self.uses_clause()?,
                (_, T::Ident | T::Resource) => self.foreign_clause(ForeignClause)?,
                _ => {
                    self.error_here(
                        "expected-foreign-clause",
                        format_args!(
                            "a foreign declaration holds clauses, one per line, and its functions"
                        ),
                    )?;
                    self.sync_to_member()?;
                }
            }
            self.end_member(format_args!("expected a newline after this clause"))?;
        }
        self.expect(T::RBrace)?;
        self.close(mark, ForeignItem)?;
        Ok(())
    }

    fn foreign_member(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        let introducer = self.nth(0)?;
        self.advance()?;
        self.expect(T::Ident)?;
        if introducer == T::Resource {
            self.expect(T::LBrace)?;
            loop {
                self.skip_newlines()?;
                if self.at(T::RBrace)? || self.at_eof()? {
                    break;
                }
                if self.at(T::Fn)? {
                    self.foreign_member()?;
                } else {
                    self.error_here(
                        "expected-foreign-clause",
                        format_args!(
                            "a component resource holds function signatures: `fn name(...)`"
                        ),
                    )?;
                    self.sync_to_member()?;
                }
                self.end_member(format_args!("expected a newline after this function"))?;
            }
            self.expect(T::RBrace)?;
        } else {
            self.parse_rule(Rule::Parameters)?;
            if self.eat(T::Arrow)? {
                self.type_ref()?;
            }
            if self.at(T::Uses)? {
                self.uses_clause()?;
            }
        }
        self.close(mark, ForeignMember)?;
        Ok(())
    }

    fn at_function_clause(&self) -> Result<bool, CompilerError> {
        let mut ahead = 0;
        while self.nth(ahead)? == T::Newline {
            ahead += 1;
        }
        let text = self.text_at(ahead)?;
        Ok(self.nth(ahead)? == T::Uses
            || (self.nth(ahead)? == T::Ident && FN_CLAUSES.contains(&text)))
    }

    fn foreign_clause(&mut self, kind: NodeKind) -> Result<(), CompilerError> {
        let mark = self.open()?;
        self.advance()?;
        while !self.at_member_end()? {
            match self.nth(0)? {
                T::StringOpen => {
                    self.string_expr()?;
                }
                kind if is_word_part(kind) => self.clause_word()?,
                _ => {
                    self.error_here(
                        "expected-foreign-clause",
                        format_args!("a clause is a word, then words, numbers and strings"),
                    )?;
                    self.sync_to_member()?;
                }
            }
        }
        self.close(mark, kind)?;
        Ok(())
    }

    /// `size-or-error`, `a.b` and `-1` are single words: their parts touch.
    fn clause_word(&mut self) -> Result<(), CompilerError> {
        let mark = self.open()?;
        loop {
            let touching = self.flush_right_at(0)?;
            self.advance()?;
            if !touching || !is_word_part(self.nth(0)?) {
                break;
            }
        }
        self.close(mark, ClauseWord)?;
        Ok(())
    }
}

fn is_word_part(kind: TokenKind) -> bool {
    kind.is_word() || matches!(kind, T::Int | T::Minus | T::Dot)
}
