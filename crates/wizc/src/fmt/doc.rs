//! A Wadler/Lindig pretty-printing engine: the layout algebra `fmt` builds into.
//! A `Group` renders flat when it fits; a hard break inside forces every enclosing group to break.

use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{append_text, copy_text};

use super::{Budget, Buffer};

const INDENT: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct DocId(u32);

#[derive(Debug)]
enum Node {
    Text(String),
    /// Source text whose internal line breaks and indentation are semantic.
    VerbatimBlock(String),
    /// Source text holding a line break that leaves enclosing groups free to stay flat.
    MultilineText(String),
    /// A space when flat, a newline when broken.
    Line,
    /// Nothing when flat, a newline when broken.
    SoftLine,
    /// Ends the line in either mode, unless already ended: [`Node::Blank`] asks for an empty one.
    HardLine,
    /// An always-empty line, then a newline.
    Blank,
    /// Renders nothing, but forces every enclosing group to break.
    BreakParent,
    /// A space, but only when something is already on this line.
    SoftSpace,
    /// `(broken, flat)`: a trailing comma that appears only in broken layout.
    IfBreak(&'static str, &'static str),
    Concat(Buffer<DocId>),
    Indent(DocId),
    Group(DocId),
}

pub(super) struct Arena<'budget> {
    budget: &'budget dyn Budget,
    nodes: Buffer<Node>,
    /// Per node: whether it has to be laid out broken, for a forced break or a caller's decision.
    must_break: Buffer<bool>,
}

impl<'budget> Arena<'budget> {
    pub(super) fn new(budget: &'budget dyn Budget) -> Self {
        Self {
            budget,
            nodes: Buffer::new(),
            must_break: Buffer::new(),
        }
    }

    pub(super) fn must_break(&self, id: DocId) -> bool {
        self.must_break[id.0 as usize]
    }

    pub(super) fn text(&mut self, text: impl AsRef<str>) -> Result<DocId, CompilerError> {
        let text = copy_text(self.budget, text.as_ref())?;
        self.push(Node::Text(text), false)
    }

    pub(super) fn verbatim_block(&mut self, text: String) -> Result<DocId, CompilerError> {
        self.push(Node::VerbatimBlock(text), true)
    }

    pub(super) fn multiline_text(&mut self, text: String) -> Result<DocId, CompilerError> {
        self.push(Node::MultilineText(text), false)
    }

    pub(super) fn line(&mut self) -> Result<DocId, CompilerError> {
        self.push(Node::Line, false)
    }

    pub(super) fn softline(&mut self) -> Result<DocId, CompilerError> {
        self.push(Node::SoftLine, false)
    }

    pub(super) fn hardline(&mut self) -> Result<DocId, CompilerError> {
        self.push(Node::HardLine, true)
    }

    pub(super) fn blank(&mut self) -> Result<DocId, CompilerError> {
        self.push(Node::Blank, true)
    }

    pub(super) fn if_break(
        &mut self,
        broken: &'static str,
        flat: &'static str,
    ) -> Result<DocId, CompilerError> {
        self.push(Node::IfBreak(broken, flat), false)
    }

    pub(super) fn break_parent(&mut self) -> Result<DocId, CompilerError> {
        self.push(Node::BreakParent, true)
    }

    pub(super) fn soft_space(&mut self) -> Result<DocId, CompilerError> {
        self.push(Node::SoftSpace, false)
    }

    pub(super) fn nil(&mut self) -> Result<DocId, CompilerError> {
        self.push(Node::Concat(Buffer::new()), false)
    }

    pub(super) fn concat(&mut self, parts: Buffer<DocId>) -> Result<DocId, CompilerError> {
        if parts.len() == 1 {
            return Ok(parts[0]);
        }
        let mut must_break = false;
        for part in parts.iter() {
            self.budget.work(1)?;
            if self.must_break(*part) {
                must_break = true;
                break;
            }
        }
        self.push(Node::Concat(parts), must_break)
    }

    pub(super) fn indent(&mut self, inner: DocId) -> Result<DocId, CompilerError> {
        let must_break = self.must_break(inner);
        self.push(Node::Indent(inner), must_break)
    }

    pub(super) fn group(&mut self, inner: DocId) -> Result<DocId, CompilerError> {
        let must_break = self.must_break(inner);
        self.push(Node::Group(inner), must_break)
    }

    pub(super) fn render(&self, root: DocId, width: usize) -> Result<String, CompilerError> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("fmt.render");
        self.budget.work(1)?;
        let mut output = Output {
            budget: self.budget,
            text: String::new(),
            capacity: 0,
            column: 0,
            line_indent: 0,
        };
        self.budget.nodes(1)?;
        let mut stack: Buffer<Frame> = Buffer::from_iter(
            self.budget,
            [Frame {
                indent: 0,
                mode: Mode::Break,
                doc: root,
            }],
        )?;
        while !stack.is_empty() {
            self.budget.work(1)?;
            let Frame { indent, mode, doc } = stack.pop().expect("a render frame");
            match &self.nodes[doc.0 as usize] {
                Node::Text(text) => {
                    output.append(text)?;
                    output.column += width_of(self.budget, text)?;
                }
                Node::VerbatimBlock(text) | Node::MultilineText(text) => {
                    output.append(text)?;
                    output.column = last_width(self.budget, text)?;
                    output.line_indent = 0;
                }
                Node::Line if mode == Mode::Flat => {
                    output.append(" ")?;
                    output.column += 1;
                }
                Node::Line | Node::HardLine => output.end_line(indent)?,
                Node::SoftLine => {
                    if mode == Mode::Break {
                        output.newline(indent)?;
                    }
                }
                Node::Blank => output.blank_line(indent)?,
                Node::BreakParent => {}
                Node::SoftSpace => output.soft_space()?,
                Node::IfBreak(broken, flat) => {
                    let text = if mode == Mode::Break { broken } else { flat };
                    output.append(text)?;
                    output.column += width_of(self.budget, text)?;
                }
                Node::Concat(parts) => self.push_parts(&mut stack, parts, indent, mode)?,
                Node::Indent(inner) => stack.push_record(
                    self.budget,
                    Frame {
                        indent: indent + INDENT,
                        mode,
                        doc: *inner,
                    },
                )?,
                Node::Group(inner) => {
                    let flat = Frame {
                        indent,
                        mode: Mode::Flat,
                        doc: *inner,
                    };
                    let mode = if self.must_break(doc) {
                        Mode::Break
                    } else if self.fits(width as i64 - output.column as i64, flat, &stack)? {
                        Mode::Flat
                    } else {
                        Mode::Break
                    };
                    stack.push_record(self.budget, Frame { mode, ..flat })?;
                }
            }
        }
        output.finish()
    }

    fn push(&mut self, node: Node, must_break: bool) -> Result<DocId, CompilerError> {
        self.budget.nodes(1)?;
        let index = u32::try_from(self.nodes.len()).map_err(|_| self.budget.overflow_error())?;
        let required = self
            .nodes
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        self.nodes.reserve(self.budget, required)?;
        self.must_break.reserve(self.budget, required)?;
        self.nodes.push(self.budget, node)?;
        self.must_break.push(self.budget, must_break)?;
        Ok(DocId(index))
    }

    fn push_parts(
        &self,
        frames: &mut Buffer<Frame>,
        parts: &[DocId],
        indent: usize,
        mode: Mode,
    ) -> Result<(), CompilerError> {
        for part in parts.iter().rev() {
            self.budget.work(1)?;
            frames.push_record(
                self.budget,
                Frame {
                    indent,
                    mode,
                    doc: *part,
                },
            )?;
        }
        Ok(())
    }

    /// Whether `start`, and everything up to the next real break, fits in `remaining` columns.
    fn fits(
        &self,
        mut remaining: i64,
        start: Frame,
        rest: &[Frame],
    ) -> Result<bool, CompilerError> {
        self.budget.nodes(1)?;
        let mut pending = Buffer::from_iter(self.budget, [start])?;
        let mut rest_left = rest.len();
        loop {
            self.budget.work(1)?;
            if remaining < 0 {
                return Ok(false);
            }
            let Frame { indent, mode, doc } = if let Some(frame) = pending.pop() {
                frame
            } else {
                if rest_left == 0 {
                    return Ok(true);
                }
                rest_left -= 1;
                rest[rest_left]
            };
            match &self.nodes[doc.0 as usize] {
                Node::Text(text) => remaining -= width_of(self.budget, text)? as i64,
                Node::VerbatimBlock(_) | Node::HardLine | Node::Blank => return Ok(true),
                Node::MultilineText(text) => {
                    return Ok(remaining >= first_width(self.budget, text)? as i64);
                }
                Node::Line | Node::SoftLine if mode == Mode::Break => return Ok(true),
                Node::Line | Node::SoftSpace => remaining -= 1,
                Node::SoftLine | Node::BreakParent => {}
                Node::IfBreak(broken, flat) => {
                    let text = if mode == Mode::Break { broken } else { flat };
                    remaining -= width_of(self.budget, text)? as i64;
                }
                Node::Concat(parts) => self.push_parts(&mut pending, parts, indent, mode)?,
                Node::Indent(inner) => pending.push_record(
                    self.budget,
                    Frame {
                        indent: indent + INDENT,
                        mode,
                        doc: *inner,
                    },
                )?,
                Node::Group(inner) => {
                    let mode = if self.must_break(doc) {
                        Mode::Break
                    } else {
                        mode
                    };
                    pending.push_record(
                        self.budget,
                        Frame {
                            indent,
                            mode,
                            doc: *inner,
                        },
                    )?;
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Frame {
    indent: usize,
    mode: Mode,
    doc: DocId,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Flat,
    Break,
}

struct Output<'budget> {
    budget: &'budget dyn Budget,
    text: String,
    capacity: u64,
    column: usize,
    line_indent: usize,
}

impl Output<'_> {
    fn append(&mut self, text: &str) -> Result<(), CompilerError> {
        append_text(self.budget, &mut self.text, &mut self.capacity, text)
    }

    fn indent_to(&mut self, indent: usize) -> Result<(), CompilerError> {
        for _ in 0..indent {
            self.budget.work(1)?;
            self.append(" ")?;
        }
        self.column = indent;
        self.line_indent = indent;
        Ok(())
    }

    fn newline(&mut self, indent: usize) -> Result<(), CompilerError> {
        trim_spaces(self.budget, &mut self.text)?;
        self.append("\n")?;
        self.indent_to(indent)
    }

    // The indent is this node's: a `}` sits a level out from a comment that ended the line.
    fn end_line(&mut self, indent: usize) -> Result<(), CompilerError> {
        trim_spaces(self.budget, &mut self.text)?;
        if self.text.is_empty() || ends_with(self.budget, &self.text, b'\n')? {
            self.indent_to(indent)
        } else {
            self.newline(indent)
        }
    }

    fn blank_line(&mut self, indent: usize) -> Result<(), CompilerError> {
        trim_spaces(self.budget, &mut self.text)?;
        if !self.text.is_empty() && !ends_with(self.budget, &self.text, b'\n')? {
            self.append("\n")?;
        }
        self.append("\n")?;
        self.indent_to(indent)
    }

    fn soft_space(&mut self) -> Result<(), CompilerError> {
        if self.column > self.line_indent && !ends_with(self.budget, &self.text, b' ')? {
            self.append(" ")?;
            self.column += 1;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<String, CompilerError> {
        trim_spaces(self.budget, &mut self.text)?;
        while ends_with(self.budget, &self.text, b'\n')? {
            self.budget.work(1)?;
            self.text.pop();
        }
        self.append("\n")?;
        Ok(self.text)
    }
}

/// The terminal columns of `text` (UAX #11): a CJK ideograph takes two and a combining mark none.
fn width_of(budget: &dyn Budget, text: &str) -> Result<usize, CompilerError> {
    budget.work(text.len() as u64)?;
    let width = unicode_width::UnicodeWidthStr::width(text);
    budget.poll()?;
    Ok(width)
}

fn first_width(budget: &dyn Budget, text: &str) -> Result<usize, CompilerError> {
    let mut end = 0;
    while end < text.len() {
        budget.work(1)?;
        if text.as_bytes()[end] == b'\n' {
            break;
        }
        end += 1;
    }
    width_of(budget, &text[..end])
}

fn last_width(budget: &dyn Budget, text: &str) -> Result<usize, CompilerError> {
    let mut start = text.len();
    while start > 0 {
        budget.work(1)?;
        if text.as_bytes()[start - 1] == b'\n' {
            break;
        }
        start -= 1;
    }
    width_of(budget, &text[start..])
}

fn trim_spaces(budget: &dyn Budget, text: &mut String) -> Result<(), CompilerError> {
    while ends_with(budget, text, b' ')? {
        budget.work(1)?;
        text.pop();
    }
    Ok(())
}

fn ends_with(budget: &dyn Budget, text: &str, byte: u8) -> Result<bool, CompilerError> {
    if text.is_empty() {
        budget.poll()?;
        return Ok(false);
    }
    budget.work(1)?;
    Ok(text.as_bytes()[text.len() - 1] == byte)
}

#[cfg(test)]
mod tests;
