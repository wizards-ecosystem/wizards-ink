use super::*;

struct NamedBinding {
    name: String,
    span: Span,
    slot: Option<u32>,
}

pub(super) struct Frame {
    remaining: std::vec::IntoIter<PatId>,
    expected: Ty,
    current_pat: PatId,
    current: Vec<NamedBinding>,
    first: Option<Vec<NamedBinding>>,
    shared: Shared,
}

impl Patterns<'_, '_> {
    pub(super) fn start_alternatives(&mut self, alts: Vec<PatId>, expected: Ty, shared: Shared) {
        let mut remaining = alts.into_iter();
        let Some(first) = remaining.next() else {
            return;
        };
        self.alternatives.push(Frame {
            remaining,
            expected: expected.clone(),
            current_pat: first,
            current: Vec::new(),
            first: None,
            shared: None,
        });
        self.pending.push(Step::Alternative);
        self.pattern(first, expected, shared);
    }

    pub(super) fn finish_alternative(&mut self) {
        let mut frame = self.alternatives.pop().expect("an active or-pattern");
        if let Some(first) = &frame.first {
            for binding in &frame.current {
                if !first.iter().any(|expected| expected.name == binding.name) {
                    self.binding_mismatch(&binding.name, binding.span);
                }
            }
            for binding in first {
                if !frame.current.iter().any(|found| found.name == binding.name) {
                    self.binding_mismatch(
                        &binding.name,
                        self.checker.ast.pat(frame.current_pat).span,
                    );
                }
            }
            frame.current.clear();
        } else {
            frame.shared = Some(std::rc::Rc::new(
                frame
                    .current
                    .iter()
                    .filter_map(|binding| binding.slot.map(|slot| (binding.name.clone(), slot)))
                    .collect(),
            ));
            frame.first = Some(std::mem::take(&mut frame.current));
        }
        if let Some(next) = frame.remaining.next() {
            let expected = frame.expected.clone();
            let shared = frame.shared.clone();
            frame.current_pat = next;
            self.alternatives.push(frame);
            self.pending.push(Step::Alternative);
            self.pattern(next, expected, shared);
        } else if let Some(parent) = self.alternatives.last_mut() {
            for binding in frame.first.expect("a completed first alternative") {
                if !parent
                    .current
                    .iter()
                    .any(|found| found.name == binding.name)
                {
                    parent.current.push(binding);
                }
            }
        }
    }

    pub(super) fn record_name(&mut self, name: &str, span: Span, slot: Option<u32>) -> bool {
        let Some(frame) = self.alternatives.last_mut() else {
            return false;
        };
        if !frame.current.iter().any(|binding| binding.name == name) {
            frame.current.push(NamedBinding {
                name: name.to_owned(),
                span,
                slot,
            });
        }
        true
    }

    pub(super) fn binding_mismatch(&mut self, name: &str, span: Span) {
        self.checker.error(
            "or-pattern-bindings",
            span,
            format!("`{name}` is not bound by every alternative of this or-pattern"),
        );
    }
}
