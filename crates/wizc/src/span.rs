#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub const fn new(start: u32, end: u32) -> Self {
        Self { start, end }
    }

    /// Answers `0` for a span whose end precedes its start: subtracting would abort the process instead of rendering a poor excerpt.
    pub fn len(&self) -> u32 {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    pub fn text<'source>(&self, source: &'source str) -> &'source str {
        &source[self.start as usize..self.end as usize]
    }
}
