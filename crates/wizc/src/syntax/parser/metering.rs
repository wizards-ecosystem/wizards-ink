use super::*;

pub(super) fn next_len(len: usize, meter: &PhaseMeter<'_>) -> Result<usize, CompilerError> {
    len.checked_add(1).ok_or_else(|| meter.overflow_error())
}

impl Parser<'_, '_, '_> {
    pub(super) fn text_is(&self, text: &str, expected: &str) -> Result<bool, CompilerError> {
        self.meter.work(1)?;
        if text.len() != expected.len() {
            return Ok(false);
        }
        for index in 0..text.len() {
            self.meter.work(1)?;
            if text.as_bytes()[index] != expected.as_bytes()[index] {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn push_event(&mut self, event: Event) -> Result<(), CompilerError> {
        self.meter.nodes(1)?;
        self.meter.work(1)?;
        let required = next_len(self.events.len(), self.meter)?;
        self.meter
            .reserve_vec(&mut self.events, &mut self.event_capacity, required)?;
        self.events.push(event);
        Ok(())
    }

    pub(super) fn push_diagnostic(&mut self, diagnostic: Diagnostic) -> Result<(), CompilerError> {
        self.meter.work(1)?;
        let required = next_len(self.diagnostics.len(), self.meter)?;
        self.meter.reserve_vec(
            &mut self.diagnostics,
            &mut self.diagnostic_capacity,
            required,
        )?;
        self.diagnostics.push(diagnostic);
        Ok(())
    }

    pub(super) fn discard_diagnostics(&mut self, keep: usize) -> Result<(), CompilerError> {
        self.meter.work((self.diagnostics.len() - keep) as u64)?;
        for diagnostic in &self.diagnostics[keep..] {
            self.meter.work(diagnostic.fixits.len() as u64)?;
            for fixit in &diagnostic.fixits {
                self.meter.work(fixit.edits.len() as u64)?;
            }
        }
        self.diagnostics.truncate(keep);
        Ok(())
    }
}

struct TreeFrame {
    kind: NodeKind,
    children: Vec<Child>,
    child_capacity: u64,
}

impl TreeFrame {
    fn push(&mut self, child: Child, meter: &PhaseMeter<'_>) -> Result<(), CompilerError> {
        meter.work(1)?;
        meter.nodes(1)?;
        let required = next_len(self.children.len(), meter)?;
        meter.reserve_vec(&mut self.children, &mut self.child_capacity, required)?;
        self.children.push(child);
        Ok(())
    }
}

fn attach_span(
    lexed: &Lexed,
    nodes: &[Node],
    children: &[Child],
    meter: &PhaseMeter<'_>,
) -> Result<Span, CompilerError> {
    let mut start = u32::MAX;
    let mut end = 0u32;
    for child in children {
        meter.work(1)?;
        let span = match child {
            Child::Token(token) => {
                meter.work(1)?;
                let token = &lexed.tokens[*token as usize];
                if is_trivia(token.kind) || token.kind == TokenKind::Eof {
                    continue;
                }
                token.span
            }
            Child::Node(node) => {
                meter.work(1)?;
                let span = nodes[node.0 as usize].span;
                if span.is_empty() {
                    continue;
                }
                span
            }
        };
        start = start.min(span.start);
        end = end.max(span.end);
    }
    if start == u32::MAX {
        meter.work(1)?;
        let at = children
            .first()
            .map(|child| match child {
                Child::Token(token) => lexed.tokens[*token as usize].span.start,
                Child::Node(node) => nodes[node.0 as usize].span.start,
            })
            .unwrap_or(0);
        Ok(Span::new(at, at))
    } else {
        Ok(Span::new(start, end))
    }
}

pub(super) fn build_tree(
    lexed: &Lexed,
    events: &mut [Event],
    meter: &PhaseMeter<'_>,
) -> Result<SyntaxTree, CompilerError> {
    let raw = &lexed.tokens;
    let mut raw_pos = 0usize;
    let mut nodes = Vec::new();
    let mut node_capacity = 0;
    let mut stack: Vec<TreeFrame> = Vec::new();
    let mut stack_capacity = 0;
    let mut wrappers: Vec<NodeKind> = Vec::new();
    let mut wrapper_capacity = 0;
    for index in 0..events.len() {
        meter.work(1)?;
        match std::mem::replace(&mut events[index], Event::Tombstone) {
            Event::Open {
                kind,
                forward_parent,
            } => {
                // A wrapped node opens after every node wrapping it, outermost first.
                wrappers.clear();
                meter.reserve_vec(&mut wrappers, &mut wrapper_capacity, 1)?;
                wrappers.push(kind);
                let mut parent = index;
                let mut link = forward_parent;
                while let Some(distance) = link {
                    meter.work(1)?;
                    parent += distance as usize;
                    match std::mem::replace(&mut events[parent], Event::Tombstone) {
                        Event::Open {
                            kind,
                            forward_parent,
                        } => {
                            let required = next_len(wrappers.len(), meter)?;
                            meter.reserve_vec(&mut wrappers, &mut wrapper_capacity, required)?;
                            wrappers.push(kind);
                            link = forward_parent;
                        }
                        Event::Close | Event::Advance | Event::Tombstone => {
                            unreachable!("a forward parent is an unopened node")
                        }
                    }
                }
                for kind in wrappers.iter().rev() {
                    meter.nodes(1)?;
                    let required = next_len(stack.len(), meter)?;
                    meter.reserve_vec(&mut stack, &mut stack_capacity, required)?;
                    stack.push(TreeFrame {
                        kind: *kind,
                        children: Vec::new(),
                        child_capacity: 0,
                    });
                }
            }
            Event::Tombstone => {}
            Event::Advance => {
                let frame = stack.last_mut().expect("open node for advance");
                loop {
                    meter.work(1)?;
                    let trivia = is_trivia(raw[raw_pos].kind);
                    let token = u32::try_from(raw_pos).map_err(|_| meter.overflow_error())?;
                    frame.push(Child::Token(token), meter)?;
                    raw_pos += 1;
                    if !trivia {
                        break;
                    }
                }
            }
            Event::Close => {
                let mut frame = stack.pop().expect("open node for close");
                if stack.is_empty() {
                    while raw_pos < raw.len() {
                        meter.work(1)?;
                        let token = u32::try_from(raw_pos).map_err(|_| meter.overflow_error())?;
                        frame.push(Child::Token(token), meter)?;
                        raw_pos += 1;
                    }
                }
                let span = attach_span(lexed, &nodes, &frame.children, meter)?;
                let id = NodeId(u32::try_from(nodes.len()).map_err(|_| meter.overflow_error())?);
                meter.nodes(1)?;
                let required = next_len(nodes.len(), meter)?;
                meter.reserve_vec(&mut nodes, &mut node_capacity, required)?;
                nodes.push(Node {
                    kind: frame.kind,
                    span,
                    children: frame.children,
                });
                if let Some(parent) = stack.last_mut() {
                    parent.push(Child::Node(id), meter)?;
                }
            }
        }
    }
    meter.nodes(1)?;
    let root = NodeId(u32::try_from(nodes.len() - 1).map_err(|_| meter.overflow_error())?);
    Ok(SyntaxTree { nodes, root })
}

#[cfg(test)]
mod tests;
