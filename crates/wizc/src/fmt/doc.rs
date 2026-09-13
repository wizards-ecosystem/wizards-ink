//! A Wadler/Lindig pretty-printing engine: the layout algebra `fmt` builds into.
//!
//! A `Group` renders flat when its contents fit the remaining width; a hard
//! break anywhere inside forces every enclosing group to break, which is how a
//! comment or a nested block propagates layout outward.

use super::{Budget, Buffer, FResult};
use crate::compiler_control::materialize::{append_text, copy_text};

pub const INDENT: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DocId(u32);

#[derive(Debug)]
enum Node {
    Text(String),
    /// Source text whose internal line breaks and indentation are semantic.
    VerbatimBlock(String),
    /// A space when flat, a newline when broken.
    Line,
    /// Nothing when flat, a newline when broken.
    SoftLine,
    /// Ends the line, in either mode, unless it is already ended, because
    /// ending an ended line is not a second line break. [Blank] is how a doc
    /// asks for an empty one.
    ///
    /// The test is the output rather than the column: the column is compared
    /// against *this* node's indent, and a line ended one level in is still an
    /// ended line. That is how a statement carrying a trailing comment came to
    /// be followed by a blank one.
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

pub struct Arena<'a> {
    meter: &'a dyn Budget,
    nodes: Buffer<Node>,
    /// Per node: whether it has to be laid out broken. Usually because it holds
    /// a break that is not optional, and sometimes because a caller decided:
    /// so the flag is named for what it means rather than for the commoner of
    /// the two reasons it becomes true.
    must_break: Buffer<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Flat,
    Break,
}

impl<'a> Arena<'a> {
    pub fn new(meter: &'a dyn Budget) -> Self {
        Self {
            meter,
            nodes: Buffer::new(),
            must_break: Buffer::new(),
        }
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

    /// Whether this document has to be laid out broken.
    pub fn must_break(&self, id: DocId) -> bool {
        self.must_break[id.0 as usize]
    }

    pub fn text(&mut self, text: impl AsRef<str>) -> FResult<DocId> {
        Ok({
            let text = copy_text(self.meter, text.as_ref())?;
            self.push(Node::Text(text), false)?
        })
    }

    pub fn verbatim_block(&mut self, text: String) -> FResult<DocId> {
        self.push(Node::VerbatimBlock(text), true)
    }

    pub fn line(&mut self) -> FResult<DocId> {
        self.push(Node::Line, false)
    }

    pub fn softline(&mut self) -> FResult<DocId> {
        self.push(Node::SoftLine, false)
    }

    pub fn hardline(&mut self) -> FResult<DocId> {
        self.push(Node::HardLine, true)
    }

    pub fn blank(&mut self) -> FResult<DocId> {
        self.push(Node::Blank, true)
    }

    pub fn if_break(&mut self, broken: &'static str, flat: &'static str) -> FResult<DocId> {
        self.push(Node::IfBreak(broken, flat), false)
    }

    pub fn break_parent(&mut self) -> FResult<DocId> {
        self.push(Node::BreakParent, true)
    }

    pub fn soft_space(&mut self) -> FResult<DocId> {
        self.push(Node::SoftSpace, false)
    }

    pub fn nil(&mut self) -> FResult<DocId> {
        self.push(Node::Concat(Buffer::new()), false)
    }

    pub fn concat(&mut self, parts: Buffer<DocId>) -> FResult<DocId> {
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

    pub fn indent(&mut self, inner: DocId) -> FResult<DocId> {
        Ok({
            let must_break = self.must_break(inner);
            self.push(Node::Indent(inner), must_break)?
        })
    }

    pub fn group(&mut self, inner: DocId) -> FResult<DocId> {
        Ok({
            let must_break = self.must_break(inner);
            self.push(Node::Group(inner), must_break)?
        })
    }

    pub fn render(&self, root: DocId, width: usize) -> FResult<String> {
        Ok({
            #[cfg(feature = "stack-profile")]
            crate::stack_profile::sample("fmt.render");
            self.meter.work(1)?;
            let mut out = String::new();
            let mut capacity = 0;
            let mut col = 0usize;
            self.meter.nodes(1)?;
            let mut stack: Buffer<(usize, Mode, DocId)> =
                Buffer::from_iter(self.meter, [(0, Mode::Break, root)])?;
            while !stack.is_empty() {
                self.meter.work(1)?;
                let (ind, mode, id) = stack.pop().expect("a render frame");
                match &self.nodes[id.0 as usize] {
                    Node::Text(text) => {
                        append_text(self.meter, &mut out, &mut capacity, text)?;
                        col += width_of(self.meter, text)?;
                    }
                    Node::VerbatimBlock(text) => {
                        append_text(self.meter, &mut out, &mut capacity, text)?;
                        col = last_width(self.meter, text)?;
                    }
                    Node::Line => {
                        if mode == Mode::Flat {
                            append_text(self.meter, &mut out, &mut capacity, " ")?;
                            col += 1;
                        } else {
                            // Ending a line that is already ended is not a second
                            // line break: [Blank] is how a doc asks for an empty
                            // line, and a trailing comment ends its own, so a block
                            // closing after one left a blank before its `}`. The
                            // indent is still this node's: the `}` sits a level out
                            // from the statement whose comment ended the line.
                            trim_spaces(self.meter, &mut out)?;
                            if out.is_empty() || ends_with(self.meter, &out, b'\n')? {
                                for _ in 0..ind {
                                    self.meter.work(1)?;
                                    append_text(self.meter, &mut out, &mut capacity, " ")?;
                                }
                                col = ind;
                            } else {
                                newline(self.meter, &mut out, &mut capacity, ind, &mut col)?;
                            }
                        }
                    }
                    Node::SoftLine => {
                        if mode == Mode::Break {
                            newline(self.meter, &mut out, &mut capacity, ind, &mut col)?;
                        }
                    }
                    Node::HardLine => {
                        trim_spaces(self.meter, &mut out)?;
                        if out.is_empty() || ends_with(self.meter, &out, b'\n')? {
                            for _ in 0..ind {
                                self.meter.work(1)?;
                                append_text(self.meter, &mut out, &mut capacity, " ")?;
                            }
                            col = ind;
                        } else {
                            newline(self.meter, &mut out, &mut capacity, ind, &mut col)?;
                        }
                    }
                    Node::BreakParent => {}
                    Node::SoftSpace => {
                        if col > ind && !ends_with(self.meter, &out, b' ')? {
                            append_text(self.meter, &mut out, &mut capacity, " ")?;
                            col += 1;
                        }
                    }
                    Node::Blank => {
                        // End the line, unless it is already ended, and then leave
                        // one empty. Ending an ended line left two.
                        trim_spaces(self.meter, &mut out)?;
                        if !out.is_empty() && !ends_with(self.meter, &out, b'\n')? {
                            append_text(self.meter, &mut out, &mut capacity, "\n")?;
                        }
                        append_text(self.meter, &mut out, &mut capacity, "\n")?;
                        for _ in 0..ind {
                            self.meter.work(1)?;
                            append_text(self.meter, &mut out, &mut capacity, " ")?;
                        }
                        col = ind;
                    }
                    Node::IfBreak(broken, flat) => {
                        let text = if mode == Mode::Break { broken } else { flat };
                        append_text(self.meter, &mut out, &mut capacity, text)?;
                        col += width_of(self.meter, text)?;
                    }
                    Node::Concat(ids) => {
                        for id in ids.iter().rev() {
                            self.meter.work(1)?;
                            stack.push_record(self.meter, (ind, mode, *id))?;
                        }
                    }
                    Node::Indent(inner) => {
                        stack.push_record(self.meter, (ind + INDENT, mode, *inner))?
                    }
                    Node::Group(inner) => {
                        let mode = if self.must_break(id) {
                            Mode::Break
                        } else if self.fits(
                            width as i64 - col as i64,
                            (ind, Mode::Flat, *inner),
                            &stack,
                        )? {
                            Mode::Flat
                        } else {
                            Mode::Break
                        };
                        stack.push_record(self.meter, (ind, mode, *inner))?;
                    }
                }
            }
            trim_spaces(self.meter, &mut out)?;
            while ends_with(self.meter, &out, b'\n')? {
                self.meter.work(1)?;
                out.pop();
            }
            append_text(self.meter, &mut out, &mut capacity, "\n")?;
            out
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
            let (ind, mode, id) = match work.pop() {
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
                        work.push_record(self.meter, (ind, mode, *id))?;
                    }
                }
                Node::Indent(inner) => {
                    work.push_record(self.meter, (ind + INDENT, mode, *inner))?
                }
                Node::Group(inner) => {
                    let mode = if self.must_break(id) {
                        Mode::Break
                    } else {
                        mode
                    };
                    work.push_record(self.meter, (ind, mode, *inner))?;
                }
            }
        }
    }
}

/// How many terminal columns `text` occupies.
///
/// Not how many characters it has. A CJK ideograph and most emoji take two
/// columns and a combining mark takes none, so counting characters left a line
/// of 40 emoji measured as 81 and printed at 121, and broke a line of 30
/// accented letters that would have fitted. The promise is one canonical style
/// at 90 *columns* (UAX #11).
fn width_of(meter: &dyn Budget, text: &str) -> FResult<usize> {
    meter.work(text.len() as u64)?;
    let width = unicode_width::UnicodeWidthStr::width(text);
    meter.poll()?;
    Ok(width)
}

fn last_width(meter: &dyn Budget, text: &str) -> FResult<usize> {
    let mut start = text.len();
    while start > 0 {
        meter.work(1)?;
        if text.as_bytes()[start - 1] == b'\n' {
            break;
        }
        start -= 1;
    }
    width_of(meter, &text[start..])
}

fn ends_with(meter: &dyn Budget, text: &str, byte: u8) -> FResult<bool> {
    if text.is_empty() {
        meter.poll()?;
        return Ok(false);
    }
    meter.work(1)?;
    Ok(text.as_bytes()[text.len() - 1] == byte)
}

fn newline(
    meter: &dyn Budget,
    out: &mut String,
    capacity: &mut u64,
    indent: usize,
    col: &mut usize,
) -> FResult<()> {
    trim_spaces(meter, out)?;
    append_text(meter, out, capacity, "\n")?;
    for _ in 0..indent {
        meter.work(1)?;
        append_text(meter, out, capacity, " ")?;
    }
    *col = indent;
    Ok(())
}

fn trim_spaces(meter: &dyn Budget, out: &mut String) -> FResult<()> {
    while ends_with(meter, out, b' ')? {
        meter.work(1)?;
        out.pop();
    }
    Ok(())
}

#[cfg(test)]
mod metering_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_stays_flat_when_it_fits() {
        let control = crate::compiler_control::CompilerControl::new(
            crate::compiler_control::CompilerProfile::default(),
        );
        let mut a = Arena::new(&control);
        let open = a.text("f(").unwrap();
        let sl = a.softline().unwrap();
        let arg = a.text("x").unwrap();
        let close = a.text(")").unwrap();
        let inner = a
            .concat(Buffer::from_iter(&control, [sl, arg]).unwrap())
            .unwrap();
        let inner = a.indent(inner).unwrap();
        let sl2 = a.softline().unwrap();
        let body = a
            .concat(Buffer::from_iter(&control, [open, inner, sl2, close]).unwrap())
            .unwrap();
        let doc = a.group(body).unwrap();
        assert_eq!(a.render(doc, 80).unwrap(), "f(x)\n");
        assert_eq!(a.render(doc, 3).unwrap(), "f(\n    x\n)\n");
    }

    #[test]
    fn a_hard_break_forces_every_enclosing_group() {
        let control = crate::compiler_control::CompilerControl::new(
            crate::compiler_control::CompilerProfile::default(),
        );
        let mut a = Arena::new(&control);
        let x = a.text("x").unwrap();
        let hl = a.hardline().unwrap();
        let y = a.text("y").unwrap();
        let body = a
            .concat(Buffer::from_iter(&control, [x, hl, y]).unwrap())
            .unwrap();
        let doc = a.group(body).unwrap();
        assert_eq!(a.render(doc, 1000).unwrap(), "x\ny\n");
    }

    #[test]
    fn blank_emits_one_empty_line() {
        let control = crate::compiler_control::CompilerControl::new(
            crate::compiler_control::CompilerProfile::default(),
        );
        let mut a = Arena::new(&control);
        let x = a.text("x").unwrap();
        let b = a.blank().unwrap();
        let y = a.text("y").unwrap();
        let doc = a
            .concat(Buffer::from_iter(&control, [x, b, y]).unwrap())
            .unwrap();
        assert_eq!(a.render(doc, 80).unwrap(), "x\n\ny\n");
    }

    #[test]
    fn deeply_nested_layouts_fit_an_ordinary_stack() {
        std::thread::spawn(|| {
            let control = crate::compiler_control::CompilerControl::new(
                crate::compiler_control::CompilerProfile::default(),
            );
            let mut a = Arena::new(&control);
            let first = a.text("界").unwrap();
            let line = a.line().unwrap();
            let last = a.text("x").unwrap();
            let mut body = a
                .concat(Buffer::from_iter(&control, [first, line, last]).unwrap())
                .unwrap();
            let empty = a.nil().unwrap();
            for _ in 0..20_000 {
                body = a
                    .concat(Buffer::from_iter(&control, [empty, body]).unwrap())
                    .unwrap();
            }
            let doc = a.group(body).unwrap();
            assert_eq!(a.render(doc, 4).unwrap(), "界 x\n");
            assert_eq!(a.render(doc, 3).unwrap(), "界\nx\n");
        })
        .join()
        .expect("document fitting and rendering fit the ordinary thread stack");
    }

    #[test]
    fn fitting_a_group_includes_the_following_document() {
        let control = crate::compiler_control::CompilerControl::new(
            crate::compiler_control::CompilerProfile::default(),
        );
        let mut a = Arena::new(&control);
        let first = a.text("a").unwrap();
        let line = a.line().unwrap();
        let last = a.text("b").unwrap();
        let body = a
            .concat(Buffer::from_iter(&control, [first, line, last]).unwrap())
            .unwrap();
        let group = a.group(body).unwrap();
        let suffix = a.text("!").unwrap();
        let doc = a
            .concat(Buffer::from_iter(&control, [group, suffix]).unwrap())
            .unwrap();
        assert_eq!(a.render(doc, 4).unwrap(), "a b!\n");
        assert_eq!(a.render(doc, 3).unwrap(), "a\nb!\n");
    }
}
