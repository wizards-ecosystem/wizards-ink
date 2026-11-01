//! A Wadler/Lindig pretty-printing engine: the layout algebra `fmt` builds into.
//! A `Group` renders flat when it fits; a hard break inside forces every enclosing group to break.

use crate::compiler_control::materialize::{append_text, copy_text};

use super::{Budget, Buffer, FResult};

pub(super) const INDENT: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct DocId(u32);

#[derive(Debug)]
enum Node {
    Text(String),
    /// Source text whose internal line breaks and indentation are semantic.
    VerbatimBlock(String),
    /// A space when flat, a newline when broken.
    Line,
    /// Nothing when flat, a newline when broken.
    SoftLine,
    /// Ends the line in either mode, unless already ended: [Node::Blank] asks for an empty one.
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

pub(super) struct Arena<'meter> {
    meter: &'meter dyn Budget,
    nodes: Buffer<Node>,
    /// Per node: whether it has to be laid out broken, for a forced break or a caller's decision.
    must_break: Buffer<bool>,
}

impl<'meter> Arena<'meter> {
    pub(super) fn new(budget: &'meter dyn Budget) -> Self {
        Self {
            meter: budget,
            nodes: Buffer::new(),
            must_break: Buffer::new(),
        }
    }

    pub(super) fn must_break(&self, id: DocId) -> bool {
        self.must_break[id.0 as usize]
    }

    pub(super) fn text(&mut self, text: impl AsRef<str>) -> FResult<DocId> {
        Ok({
            let text = copy_text(self.meter, text.as_ref())?;
            self.push(Node::Text(text), false)?
        })
    }

    pub(super) fn verbatim_block(&mut self, text: String) -> FResult<DocId> {
        self.push(Node::VerbatimBlock(text), true)
    }

    pub(super) fn line(&mut self) -> FResult<DocId> {
        self.push(Node::Line, false)
    }

    pub(super) fn softline(&mut self) -> FResult<DocId> {
        self.push(Node::SoftLine, false)
    }

    pub(super) fn hardline(&mut self) -> FResult<DocId> {
        self.push(Node::HardLine, true)
    }

    pub(super) fn blank(&mut self) -> FResult<DocId> {
        self.push(Node::Blank, true)
    }

    pub(super) fn if_break(&mut self, broken: &'static str, flat: &'static str) -> FResult<DocId> {
        self.push(Node::IfBreak(broken, flat), false)
    }

    pub(super) fn break_parent(&mut self) -> FResult<DocId> {
        self.push(Node::BreakParent, true)
    }

    pub(super) fn soft_space(&mut self) -> FResult<DocId> {
        self.push(Node::SoftSpace, false)
    }

    pub(super) fn nil(&mut self) -> FResult<DocId> {
        self.push(Node::Concat(Buffer::new()), false)
    }

    pub(super) fn concat(&mut self, parts: Buffer<DocId>) -> FResult<DocId> {
        Ok({
            if parts.len() == 1 {
                return Ok(parts[0]);
            }
            let mut must_break = false;
            for part in parts.iter() {
                self.meter.work(1)?;
                if self.must_break(*part) {
                    must_break = true;
                    break;
                }
            }
            self.push(Node::Concat(parts), must_break)?
        })
    }

    pub(super) fn indent(&mut self, inner: DocId) -> FResult<DocId> {
        Ok({
            let must_break = self.must_break(inner);
            self.push(Node::Indent(inner), must_break)?
        })
    }

    pub(super) fn group(&mut self, inner: DocId) -> FResult<DocId> {
        Ok({
            let must_break = self.must_break(inner);
            self.push(Node::Group(inner), must_break)?
        })
    }

    pub(super) fn render(&self, root: DocId, width: usize) -> FResult<String> {
        Ok({
            #[cfg(feature = "stack-profile")]
            crate::stack_profile::sample("fmt.render");
            self.meter.work(1)?;
            let mut rendered = String::new();
            let mut capacity = 0;
            let mut column = 0usize;
            self.meter.nodes(1)?;
            let mut stack: Buffer<(usize, Mode, DocId)> =
                Buffer::from_iter(self.meter, [(0, Mode::Break, root)])?;
            while !stack.is_empty() {
                self.meter.work(1)?;
                let (indent, mode, id) = stack.pop().expect("a render frame");
                match &self.nodes[id.0 as usize] {
                    Node::Text(text) => {
                        append_text(self.meter, &mut rendered, &mut capacity, text)?;
                        column += width_of(self.meter, text)?;
                    }
                    Node::VerbatimBlock(text) => {
                        append_text(self.meter, &mut rendered, &mut capacity, text)?;
                        column = last_width(self.meter, text)?;
                    }
                    Node::Line => {
                        if mode == Mode::Flat {
                            append_text(self.meter, &mut rendered, &mut capacity, " ")?;
                            column += 1;
                        } else {
                            // The indent is this node's: a `}` sits a level out from a comment that ended the line.
                            trim_spaces(self.meter, &mut rendered)?;
                            if rendered.is_empty() || ends_with(self.meter, &rendered, b'\n')? {
                                for _ in 0..indent {
                                    self.meter.work(1)?;
                                    append_text(self.meter, &mut rendered, &mut capacity, " ")?;
                                }
                                column = indent;
                            } else {
                                newline(
                                    self.meter,
                                    &mut rendered,
                                    &mut capacity,
                                    indent,
                                    &mut column,
                                )?;
                            }
                        }
                    }
                    Node::SoftLine => {
                        if mode == Mode::Break {
                            newline(
                                self.meter,
                                &mut rendered,
                                &mut capacity,
                                indent,
                                &mut column,
                            )?;
                        }
                    }
                    Node::HardLine => {
                        trim_spaces(self.meter, &mut rendered)?;
                        if rendered.is_empty() || ends_with(self.meter, &rendered, b'\n')? {
                            for _ in 0..indent {
                                self.meter.work(1)?;
                                append_text(self.meter, &mut rendered, &mut capacity, " ")?;
                            }
                            column = indent;
                        } else {
                            newline(
                                self.meter,
                                &mut rendered,
                                &mut capacity,
                                indent,
                                &mut column,
                            )?;
                        }
                    }
                    Node::BreakParent => {}
                    Node::SoftSpace => {
                        if column > indent && !ends_with(self.meter, &rendered, b' ')? {
                            append_text(self.meter, &mut rendered, &mut capacity, " ")?;
                            column += 1;
                        }
                    }
                    Node::Blank => {
                        trim_spaces(self.meter, &mut rendered)?;
                        if !rendered.is_empty() && !ends_with(self.meter, &rendered, b'\n')? {
                            append_text(self.meter, &mut rendered, &mut capacity, "\n")?;
                        }
                        append_text(self.meter, &mut rendered, &mut capacity, "\n")?;
                        for _ in 0..indent {
                            self.meter.work(1)?;
                            append_text(self.meter, &mut rendered, &mut capacity, " ")?;
                        }
                        column = indent;
                    }
                    Node::IfBreak(broken, flat) => {
                        let text = if mode == Mode::Break { broken } else { flat };
                        append_text(self.meter, &mut rendered, &mut capacity, text)?;
                        column += width_of(self.meter, text)?;
                    }
                    Node::Concat(ids) => {
                        for id in ids.iter().rev() {
                            self.meter.work(1)?;
                            stack.push_record(self.meter, (indent, mode, *id))?;
                        }
                    }
                    Node::Indent(inner) => {
                        stack.push_record(self.meter, (indent + INDENT, mode, *inner))?
                    }
                    Node::Group(inner) => {
                        let mode = if self.must_break(id) {
                            Mode::Break
                        } else if self.fits(
                            width as i64 - column as i64,
                            (indent, Mode::Flat, *inner),
                            &stack,
                        )? {
                            Mode::Flat
                        } else {
                            Mode::Break
                        };
                        stack.push_record(self.meter, (indent, mode, *inner))?;
                    }
                }
            }
            trim_spaces(self.meter, &mut rendered)?;
            while ends_with(self.meter, &rendered, b'\n')? {
                self.meter.work(1)?;
                rendered.pop();
            }
            append_text(self.meter, &mut rendered, &mut capacity, "\n")?;
            rendered
        })
    }

    fn push(&mut self, node: Node, must_break: bool) -> FResult<DocId> {
        Ok({
            self.meter.nodes(1)?;
            let index = u32::try_from(self.nodes.len()).map_err(|_| self.meter.overflow_error())?;
            let required = self
                .nodes
                .len()
                .checked_add(1)
                .ok_or_else(|| self.meter.overflow_error())?;
            self.nodes.reserve(self.meter, required)?;
            self.must_break.reserve(self.meter, required)?;
            self.nodes.push(self.meter, node)?;
            self.must_break.push(self.meter, must_break)?;
            DocId(index)
        })
    }

    /// Whether `start` (and everything after it up to the next real break)
    /// fits in `remaining` columns.
    fn fits(
        &self,
        mut remaining: i64,
        start: (usize, Mode, DocId),
        rest: &[(usize, Mode, DocId)],
    ) -> FResult<bool> {
        self.meter.nodes(1)?;
        let mut work = Buffer::from_iter(self.meter, [start])?;
        let mut rest_left = rest.len();
        loop {
            self.meter.work(1)?;
            if remaining < 0 {
                return Ok(false);
            }
            let (indent, mode, id) = match work.pop() {
                Some(item) => item,
                None => {
                    if rest_left == 0 {
                        return Ok(true);
                    }
                    rest_left -= 1;
                    rest[rest_left]
                }
            };
            match &self.nodes[id.0 as usize] {
                Node::Text(text) => remaining -= width_of(self.meter, text)? as i64,
                Node::VerbatimBlock(_) => return Ok(true),
                Node::Line => {
                    if mode == Mode::Break {
                        return Ok(true);
                    }
                    remaining -= 1;
                }
                Node::SoftLine => {
                    if mode == Mode::Break {
                        return Ok(true);
                    }
                }
                Node::HardLine | Node::Blank => return Ok(true),
                Node::BreakParent => {}
                Node::SoftSpace => remaining -= 1,

                Node::IfBreak(broken, flat) => {
                    let text = if mode == Mode::Break { broken } else { flat };
                    remaining -= width_of(self.meter, text)? as i64;
                }
                Node::Concat(ids) => {
                    for id in ids.iter().rev() {
                        self.meter.work(1)?;
                        work.push_record(self.meter, (indent, mode, *id))?;
                    }
                }
                Node::Indent(inner) => {
                    work.push_record(self.meter, (indent + INDENT, mode, *inner))?
                }
                Node::Group(inner) => {
                    let mode = if self.must_break(id) {
                        Mode::Break
                    } else {
                        mode
                    };
                    work.push_record(self.meter, (indent, mode, *inner))?;
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Flat,
    Break,
}

/// The terminal columns of `text` (UAX #11): a CJK ideograph takes two and a combining mark none.
fn width_of(budget: &dyn Budget, text: &str) -> FResult<usize> {
    budget.work(text.len() as u64)?;
    let width = unicode_width::UnicodeWidthStr::width(text);
    budget.poll()?;
    Ok(width)
}

fn last_width(budget: &dyn Budget, text: &str) -> FResult<usize> {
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

fn trim_spaces(budget: &dyn Budget, rendered: &mut String) -> FResult<()> {
    while ends_with(budget, rendered, b' ')? {
        budget.work(1)?;
        rendered.pop();
    }
    Ok(())
}

fn ends_with(budget: &dyn Budget, text: &str, byte: u8) -> FResult<bool> {
    if text.is_empty() {
        budget.poll()?;
        return Ok(false);
    }
    budget.work(1)?;
    Ok(text.as_bytes()[text.len() - 1] == byte)
}

fn newline(
    budget: &dyn Budget,
    rendered: &mut String,
    capacity: &mut u64,
    indent: usize,
    column: &mut usize,
) -> FResult<()> {
    trim_spaces(budget, rendered)?;
    append_text(budget, rendered, capacity, "\n")?;
    for _ in 0..indent {
        budget.work(1)?;
        append_text(budget, rendered, capacity, " ")?;
    }
    *column = indent;
    Ok(())
}

#[cfg(test)]
mod tests;
