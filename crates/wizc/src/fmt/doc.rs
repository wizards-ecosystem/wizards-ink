//! A Wadler/Lindig pretty-printing engine: the layout algebra `fmt` builds into.
//!
//! A `Group` renders flat when its contents fit the remaining width; a hard
//! break anywhere inside forces every enclosing group to break, which is how a
//! comment or a nested block propagates layout outward.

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
    /// Ends the line, in either mode — unless it is already ended, because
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
    /// `(broken, flat)` — a trailing comma that appears only in broken layout.
    IfBreak(&'static str, &'static str),
    Concat(Vec<DocId>),
    Indent(DocId),
    Group(DocId),
}

#[derive(Default, Debug)]
pub struct Arena {
    nodes: Vec<Node>,
    /// Per node: whether it has to be laid out broken. Usually because it holds
    /// a break that is not optional, and sometimes because a caller decided —
    /// so the flag is named for what it means rather than for the commoner of
    /// the two reasons it becomes true.
    must_break: Vec<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Flat,
    Break,
}

impl Arena {
    fn push(&mut self, node: Node, must_break: bool) -> DocId {
        self.nodes.push(node);
        self.must_break.push(must_break);
        DocId(self.nodes.len() as u32 - 1)
    }

    /// Whether this document has to be laid out broken.
    pub fn must_break(&self, id: DocId) -> bool {
        self.must_break[id.0 as usize]
    }

    pub fn text(&mut self, text: impl Into<String>) -> DocId {
        self.push(Node::Text(text.into()), false)
    }

    pub fn verbatim_block(&mut self, text: impl Into<String>) -> DocId {
        self.push(Node::VerbatimBlock(text.into()), true)
    }

    pub fn line(&mut self) -> DocId {
        self.push(Node::Line, false)
    }

    pub fn softline(&mut self) -> DocId {
        self.push(Node::SoftLine, false)
    }

    pub fn hardline(&mut self) -> DocId {
        self.push(Node::HardLine, true)
    }

    pub fn blank(&mut self) -> DocId {
        self.push(Node::Blank, true)
    }

    pub fn if_break(&mut self, broken: &'static str, flat: &'static str) -> DocId {
        self.push(Node::IfBreak(broken, flat), false)
    }

    pub fn break_parent(&mut self) -> DocId {
        self.push(Node::BreakParent, true)
    }

    pub fn soft_space(&mut self) -> DocId {
        self.push(Node::SoftSpace, false)
    }

    pub fn nil(&mut self) -> DocId {
        self.push(Node::Concat(Vec::new()), false)
    }

    pub fn concat(&mut self, parts: Vec<DocId>) -> DocId {
        if parts.len() == 1 {
            return parts[0];
        }
        let must_break = parts.iter().any(|p| self.must_break(*p));
        self.push(Node::Concat(parts), must_break)
    }

    pub fn indent(&mut self, inner: DocId) -> DocId {
        let must_break = self.must_break(inner);
        self.push(Node::Indent(inner), must_break)
    }

    pub fn group(&mut self, inner: DocId) -> DocId {
        let must_break = self.must_break(inner);
        self.push(Node::Group(inner), must_break)
    }

    pub fn render(&self, root: DocId, width: usize) -> String {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("fmt.render");
        let mut out = String::new();
        let mut col = 0usize;
        let mut stack: Vec<(usize, Mode, DocId)> = vec![(0, Mode::Break, root)];
        while let Some((ind, mode, id)) = stack.pop() {
            match &self.nodes[id.0 as usize] {
                Node::Text(text) => {
                    out.push_str(text);
                    col += width_of(text);
                }
                Node::VerbatimBlock(text) => {
                    out.push_str(text);
                    col = text.rsplit('\n').next().map_or(0, width_of);
                }
                Node::Line => {
                    if mode == Mode::Flat {
                        out.push(' ');
                        col += 1;
                    } else {
                        // Ending a line that is already ended is not a second
                        // line break — [Blank] is how a doc asks for an empty
                        // line, and a trailing comment ends its own, so a block
                        // closing after one left a blank before its `}`. The
                        // indent is still this node's: the `}` sits a level out
                        // from the statement whose comment ended the line.
                        trim_spaces(&mut out);
                        if out.is_empty() || out.ends_with('\n') {
                            for _ in 0..ind {
                                out.push(' ');
                            }
                            col = ind;
                        } else {
                            newline(&mut out, ind, &mut col);
                        }
                    }
                }
                Node::SoftLine => {
                    if mode == Mode::Break {
                        newline(&mut out, ind, &mut col);
                    }
                }
                Node::HardLine => {
                    trim_spaces(&mut out);
                    if out.is_empty() || out.ends_with('\n') {
                        for _ in 0..ind {
                            out.push(' ');
                        }
                        col = ind;
                    } else {
                        newline(&mut out, ind, &mut col);
                    }
                }
                Node::BreakParent => {}
                Node::SoftSpace => {
                    if col > ind && !out.ends_with(' ') {
                        out.push(' ');
                        col += 1;
                    }
                }
                Node::Blank => {
                    // End the line, unless it is already ended, and then leave
                    // one empty. Ending an ended line left two.
                    trim_spaces(&mut out);
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push('\n');
                    for _ in 0..ind {
                        out.push(' ');
                    }
                    col = ind;
                }
                Node::IfBreak(broken, flat) => {
                    let text = if mode == Mode::Break { broken } else { flat };
                    out.push_str(text);
                    col += width_of(text);
                }
                Node::Concat(ids) => {
                    for id in ids.iter().rev() {
                        stack.push((ind, mode, *id));
                    }
                }
                Node::Indent(inner) => stack.push((ind + INDENT, mode, *inner)),
                Node::Group(inner) => {
                    let mode = if self.must_break(id) {
                        Mode::Break
                    } else if self.fits(
                        width as i64 - col as i64,
                        (ind, Mode::Flat, *inner),
                        &stack,
                    ) {
                        Mode::Flat
                    } else {
                        Mode::Break
                    };
                    stack.push((ind, mode, *inner));
                }
            }
        }
        trim_spaces(&mut out);
        while out.ends_with('\n') {
            out.pop();
        }
        out.push('\n');
        out
    }

    /// Whether `start` — and everything after it up to the next real break —
    /// fits in `remaining` columns.
    fn fits(
        &self,
        mut remaining: i64,
        start: (usize, Mode, DocId),
        rest: &[(usize, Mode, DocId)],
    ) -> bool {
        let mut work = vec![start];
        let mut rest_left = rest.len();
        loop {
            if remaining < 0 {
                return false;
            }
            let (ind, mode, id) = match work.pop() {
                Some(item) => item,
                None => {
                    if rest_left == 0 {
                        return true;
                    }
                    rest_left -= 1;
                    rest[rest_left]
                }
            };
            match &self.nodes[id.0 as usize] {
                Node::Text(text) => remaining -= width_of(text) as i64,
                Node::VerbatimBlock(_) => return true,
                Node::Line => {
                    if mode == Mode::Break {
                        return true;
                    }
                    remaining -= 1;
                }
                Node::SoftLine => {
                    if mode == Mode::Break {
                        return true;
                    }
                }
                Node::HardLine | Node::Blank => return true,
                Node::BreakParent => {}
                Node::SoftSpace => remaining -= 1,

                Node::IfBreak(broken, flat) => {
                    let text = if mode == Mode::Break { broken } else { flat };
                    remaining -= width_of(text) as i64;
                }
                Node::Concat(ids) => {
                    for id in ids.iter().rev() {
                        work.push((ind, mode, *id));
                    }
                }
                Node::Indent(inner) => work.push((ind + INDENT, mode, *inner)),
                Node::Group(inner) => {
                    let mode = if self.must_break(id) {
                        Mode::Break
                    } else {
                        mode
                    };
                    work.push((ind, mode, *inner));
                }
            }
        }
    }
}

/// How many terminal columns `text` occupies.
///
/// Not how many characters it has. A CJK ideograph and most emoji take two
/// columns and a combining mark takes none, so counting characters left a line
/// of 40 emoji measured as 81 and printed at 121 — and broke a line of 30
/// accented letters that would have fitted. The promise is one canonical style
/// at 90 *columns* (UAX #11).
fn width_of(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

fn newline(out: &mut String, indent: usize, col: &mut usize) {
    trim_spaces(out);
    out.push('\n');
    for _ in 0..indent {
        out.push(' ');
    }
    *col = indent;
}

fn trim_spaces(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_stays_flat_when_it_fits() {
        let mut a = Arena::default();
        let open = a.text("f(");
        let sl = a.softline();
        let arg = a.text("x");
        let close = a.text(")");
        let inner = a.concat(vec![sl, arg]);
        let inner = a.indent(inner);
        let sl2 = a.softline();
        let body = a.concat(vec![open, inner, sl2, close]);
        let doc = a.group(body);
        assert_eq!(a.render(doc, 80), "f(x)\n");
        assert_eq!(a.render(doc, 3), "f(\n    x\n)\n");
    }

    #[test]
    fn a_hard_break_forces_every_enclosing_group() {
        let mut a = Arena::default();
        let x = a.text("x");
        let hl = a.hardline();
        let y = a.text("y");
        let body = a.concat(vec![x, hl, y]);
        let doc = a.group(body);
        assert_eq!(a.render(doc, 1000), "x\ny\n");
    }

    #[test]
    fn blank_emits_one_empty_line() {
        let mut a = Arena::default();
        let x = a.text("x");
        let b = a.blank();
        let y = a.text("y");
        let doc = a.concat(vec![x, b, y]);
        assert_eq!(a.render(doc, 80), "x\n\ny\n");
    }

    #[test]
    fn deeply_nested_layouts_fit_an_ordinary_stack() {
        std::thread::spawn(|| {
            let mut a = Arena::default();
            let first = a.text("界");
            let line = a.line();
            let last = a.text("x");
            let mut body = a.concat(vec![first, line, last]);
            let empty = a.nil();
            for _ in 0..20_000 {
                body = a.concat(vec![empty, body]);
            }
            let doc = a.group(body);
            assert_eq!(a.render(doc, 4), "界 x\n");
            assert_eq!(a.render(doc, 3), "界\nx\n");
        })
        .join()
        .expect("document fitting and rendering fit the ordinary thread stack");
    }

    #[test]
    fn fitting_a_group_includes_the_following_document() {
        let mut a = Arena::default();
        let first = a.text("a");
        let line = a.line();
        let last = a.text("b");
        let body = a.concat(vec![first, line, last]);
        let group = a.group(body);
        let suffix = a.text("!");
        let doc = a.concat(vec![group, suffix]);
        assert_eq!(a.render(doc, 4), "a b!\n");
        assert_eq!(a.render(doc, 3), "a\nb!\n");
    }
}
