use crate::compiler_control::materialize::copy_text;
use crate::db::phase::scan;
use crate::syntax::token::TokenKind as T;
use crate::syntax::tree::NodeId;

use super::buffer::Buffer;
use super::doc::DocId;
use super::sequence::Piece;
use super::{Builder, FResult};

struct Comment {
    text: String,
    own_line: bool,
    blank_before: bool,
}

struct Gap {
    comments: Buffer<Comment>,
    /// Newlines between the last comment (or the previous token) and the target.
    newlines: usize,
}

impl Builder<'_> {
    pub(super) fn closing_doc(&mut self, close: Option<usize>) -> FResult<DocId> {
        if let Some(close) = close
            && let Some(doc) = self.closing_comments(close)?
        {
            return Ok(doc);
        }
        self.arena.nil()
    }

    pub(super) fn leading_doc(&mut self, child: NodeId) -> FResult<DocId> {
        match self.first_token(child)? {
            Some(index) => self.gap_doc(index),
            None => self.arena.nil(),
        }
    }

    /// Comments mid-construct; the output line decides on a space or a break, so layout does.
    pub(super) fn gap_doc(&mut self, target: usize) -> FResult<DocId> {
        let gap = self.gap(target)?;
        if gap.comments.is_empty() {
            return self.arena.nil();
        }
        let mut parts = Buffer::new();
        for comment in gap.comments {
            self.meter.work(1)?;
            let lead = match (comment.own_line, comment.blank_before) {
                (true, true) => self.arena.blank()?,
                (true, false) => self.arena.hardline()?,
                (false, _) => self.arena.soft_space()?,
            };
            parts.push(self.meter, lead)?;
            let text = self.arena.text(comment.text)?;
            let line_end = self.arena.hardline()?;
            parts.push(self.meter, text)?;
            parts.push(self.meter, line_end)?;
        }
        self.arena.concat(parts)
    }

    /// Comments before a closing delimiter, or `None`, which tells `( // note )` from `()`.
    pub(super) fn closing_comments(&mut self, target: usize) -> FResult<Option<DocId>> {
        let gap = self.gap(target)?;
        if gap.comments.is_empty() {
            return Ok(None);
        }
        let mut parts = Buffer::new();
        for comment in gap.comments {
            self.meter.work(1)?;
            let line_break = if comment.blank_before {
                self.arena.blank()?
            } else {
                self.arena.hardline()?
            };
            let text = self.arena.text(comment.text)?;
            parts.push(self.meter, line_break)?;
            parts.push(self.meter, text)?;
        }
        Ok(Some(self.arena.concat(parts)?))
    }

    pub(super) fn leading_pieces(
        &mut self,
        target: usize,
        pieces: &mut Buffer<Piece>,
    ) -> FResult<usize> {
        let gap = self.gap(target)?;
        for comment in gap.comments {
            self.meter.work(1)?;
            let text = self.arena.text(comment.text)?;
            // A comment runs to the end of its line, so what holds one cannot measure as flat.
            let line_break = self.arena.break_parent()?;
            let doc = self.concat([text, line_break])?;
            pieces.push_record(
                self.meter,
                Piece {
                    doc,
                    blank_before: comment.blank_before,
                },
            )?;
        }
        Ok(gap.newlines)
    }

    /// A same-line comment and the end of its line, so nothing a caller emits next lands inside it.
    pub(super) fn trailing_comment(&mut self) -> FResult<Option<DocId>> {
        let Some(comment) = self.trailing_comment_before_break()? else {
            return Ok(None);
        };
        let line_end = self.arena.hardline()?;
        Ok(Some(self.concat([comment, line_end])?))
    }

    /// The same comment, for a caller about to break the line: ending it twice leaves a blank one.
    // One space, never column-aligned: alignment makes an edit rewrite its neighbours, and
    // mechanical `uses` rewrites would land that churn in every effect diff.
    pub(super) fn trailing_comment_before_break(&mut self) -> FResult<Option<DocId>> {
        let mut index = self.cursor;
        let mut passed_comma = false;
        loop {
            self.meter.work(1)?;
            match self.lexed.tokens.get(index).map(|token| token.kind) {
                Some(T::Whitespace) => index += 1,
                // Which separator the author used must not decide what a comment documents.
                Some(T::Comma) if !passed_comma => {
                    passed_comma = true;
                    index += 1;
                }
                Some(T::Comment | T::DocComment) => {
                    let text = self.comment_text(index)?;
                    self.cursor = index + 1;
                    let space = self.arena.soft_space()?;
                    let text = self.arena.text(text)?;
                    let line_break = self.arena.break_parent()?;
                    return Ok(Some(self.concat([space, text, line_break])?));
                }
                _ => return Ok(None),
            }
        }
    }

    pub(super) fn trailing_comment_or_nil(&mut self) -> FResult<DocId> {
        match self.trailing_comment_before_break()? {
            Some(doc) => Ok(doc),
            None => self.arena.nil(),
        }
    }

    pub(super) fn collect_comments(
        &mut self,
        target: usize,
        comments: &mut Buffer<String>,
    ) -> FResult<()> {
        let gap = self.gap(target)?;
        comments.extend(
            self.meter,
            gap.comments.into_iter().map(|comment| comment.text),
        )
    }

    /// Consumes a token without emitting it, setting its comments aside.
    pub(super) fn consume_quietly(
        &mut self,
        index: usize,
        comments: &mut Buffer<String>,
    ) -> FResult<()> {
        self.collect_comments(index, comments)?;
        self.advance_past(index);
        Ok(())
    }

    pub(super) fn has_comments(&self, first: usize, last: usize) -> FResult<bool> {
        for index in first..=last {
            self.meter.work(1)?;
            if matches!(self.kind(index), T::Comment | T::DocComment) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Consumes raw tokens up to `target`, collecting the comments and blank lines between.
    fn gap(&mut self, target: usize) -> FResult<Gap> {
        let mut comments = Buffer::new();
        let mut newlines = 0usize;
        while self.cursor < target {
            self.meter.work(1)?;
            let index = self.cursor;
            self.cursor += 1;
            match self.kind(index) {
                T::Newline => newlines += 1,
                T::Comment | T::DocComment => {
                    comments.push_record(
                        self.meter,
                        Comment {
                            text: self.comment_text(index)?,
                            own_line: newlines > 0 || !self.emitted_any,
                            blank_before: newlines >= 2,
                        },
                    )?;
                    newlines = 0;
                }
                _ => {}
            }
        }
        Ok(Gap { comments, newlines })
    }

    fn comment_text(&self, index: usize) -> FResult<String> {
        let text = scan::trim_end(self.meter, self.token_text(index))?;
        copy_text(self.meter, text)
    }
}
