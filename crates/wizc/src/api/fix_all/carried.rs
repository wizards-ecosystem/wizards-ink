use crate::admission::{MeteredVec, charge_scalar_collection_retirement_walk};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::syntax::lexer::Lexed;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::is_trivia;

pub(super) struct Tokens<'source> {
    source: &'source str,
    tokens: MeteredVec<Token>,
}

impl<'source> Tokens<'source> {
    /// The tokens formatting keeps: newlines and trivia are layout.
    pub(super) fn of(
        request: &CompilerRequest,
        lexed: &Lexed,
        source: &'source str,
    ) -> Result<Self, CompilerError> {
        let mut tokens = MeteredVec::new();
        for token in &lexed.tokens {
            request.work(1)?;
            if !is_trivia(token.kind) && !matches!(token.kind, TokenKind::Newline | TokenKind::Eof)
            {
                tokens.push(request, *token)?;
            }
        }
        Ok(Self { source, tokens })
    }

    /// The token an offset falls in or before, or the end.
    pub(super) fn at(
        &self,
        request: &CompilerRequest,
        offset: u32,
    ) -> Result<usize, CompilerError> {
        request.work(u64::from(usize::BITS - self.tokens.items.len().leading_zeros()) + 1)?;
        Ok(self
            .tokens
            .items
            .partition_point(|token| token.span.end <= offset))
    }

    fn len(&self) -> usize {
        self.tokens.items.len()
    }

    fn same_kind(&self, index: usize, other: &Self, at: usize) -> bool {
        self.tokens.items[index].kind == other.tokens.items[at].kind
    }

    fn same_text(
        &self,
        request: &CompilerRequest,
        index: usize,
        other: &Self,
        at: usize,
    ) -> Result<bool, CompilerError> {
        request.text_eq(
            self.tokens.items[index].span.text(self.source),
            other.tokens.items[at].span.text(other.source),
        )
    }

    pub(super) fn retire(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        charge_scalar_collection_retirement_walk(
            request,
            self.tokens.capacity,
            self.tokens.items.len(),
        )
    }
}

/// For each token of `after`, and its end, the token of `before` it was kept from: aligned by kind through a
/// shortest edit script, and kept only where its text is unchanged, so a token a fix rewrote is kept from nothing.
pub(super) fn kept_from(
    request: &CompilerRequest,
    before: &Tokens<'_>,
    after: &Tokens<'_>,
) -> Result<MeteredVec<Option<usize>>, CompilerError> {
    let (n, m) = (before.len(), after.len());
    let mut kept = MeteredVec::new();
    for _ in 0..=m {
        kept.push(request, None)?;
    }
    kept.items[m] = Some(n);
    align(request, before, after, (n, m), &mut kept)?;
    for at in 0..m {
        request.work(1)?;
        if let Some(index) = kept.items[at]
            && !before.same_text(request, index, after, at)?
        {
            kept.items[at] = None;
        }
    }
    Ok(kept)
}

// Myers' linear-space refinement: each region's middle snake is kept, and the regions before and after it are aligned in turn.
fn align(
    request: &CompilerRequest,
    before: &Tokens<'_>,
    after: &Tokens<'_>,
    (n, m): (usize, usize),
    kept: &mut MeteredVec<Option<usize>>,
) -> Result<(), CompilerError> {
    let mut regions = MeteredVec::new();
    regions.push(request, (0, n, 0, m))?;
    while let Some((mut low, mut high, mut start, mut end)) = regions.items.pop() {
        request.work(1)?;
        while low < high && start < end && before.same_kind(low, after, start) {
            request.work(1)?;
            kept.items[start] = Some(low);
            low += 1;
            start += 1;
        }
        while low < high && start < end && before.same_kind(high - 1, after, end - 1) {
            request.work(1)?;
            kept.items[end - 1] = Some(high - 1);
            high -= 1;
            end -= 1;
        }
        if low == high || start == end {
            continue;
        }
        let snake = middle_snake(request, before, after, (low, high), (start, end))?;
        for step in 0..snake.length {
            request.work(1)?;
            kept.items[snake.y + step] = Some(snake.x + step);
        }
        regions.push(request, (low, snake.x, start, snake.y))?;
        regions.push(
            request,
            (snake.x + snake.length, high, snake.y + snake.length, end),
        )?;
    }
    charge_scalar_collection_retirement_walk(request, regions.capacity, regions.items.len())
}

/// A run of tokens of `before` from `x` aligned with a run of `after` from `y`.
struct Snake {
    x: usize,
    y: usize,
    length: usize,
}

/// The snake a shortest edit script of a region with differing ends passes through at its middle edit, found by
/// searching forward from the start and backward from the end until the two frontiers meet.
fn middle_snake(
    request: &CompilerRequest,
    before: &Tokens<'_>,
    after: &Tokens<'_>,
    (low, high): (usize, usize),
    (start, end): (usize, usize),
) -> Result<Snake, CompilerError> {
    let (n, m) = (high - low, end - start);
    let delta = n as isize - m as isize;
    let odd = delta % 2 != 0;
    let limit = (n + m).div_ceil(2);
    let offset = limit as isize + 1;
    let mut forward = MeteredVec::new();
    let mut backward = MeteredVec::new();
    for _ in 0..2 * limit + 3 {
        forward.push(request, 0usize)?;
        backward.push(request, 0usize)?;
    }
    let at = |k: isize| (offset + k) as usize;
    let mut found = None;
    'search: for d in 0..=limit as isize {
        for k in (-d..=d).step_by(2) {
            request.work(1)?;
            let mut x =
                if k == -d || (k != d && forward.items[at(k - 1)] < forward.items[at(k + 1)]) {
                    forward.items[at(k + 1)]
                } else {
                    forward.items[at(k - 1)] + 1
                };
            let mut y = (x as isize - k) as usize;
            let (x0, y0) = (x, y);
            while x < n && y < m && before.same_kind(low + x, after, start + y) {
                request.work(1)?;
                x += 1;
                y += 1;
            }
            forward.items[at(k)] = x;
            let reverse = delta - k;
            if odd && reverse.abs() < d && x + backward.items[at(reverse)] >= n {
                found = Some(Snake {
                    x: low + x0,
                    y: start + y0,
                    length: x - x0,
                });
                break 'search;
            }
        }
        for k in (-d..=d).step_by(2) {
            request.work(1)?;
            let mut x =
                if k == -d || (k != d && backward.items[at(k - 1)] < backward.items[at(k + 1)]) {
                    backward.items[at(k + 1)]
                } else {
                    backward.items[at(k - 1)] + 1
                };
            let mut y = (x as isize - k) as usize;
            let x0 = x;
            while x < n && y < m && before.same_kind(high - 1 - x, after, end - 1 - y) {
                request.work(1)?;
                x += 1;
                y += 1;
            }
            backward.items[at(k)] = x;
            let ahead = delta - k;
            if !odd && ahead.abs() <= d && x + forward.items[at(ahead)] >= n {
                found = Some(Snake {
                    x: high - x,
                    y: end - y,
                    length: x - x0,
                });
                break 'search;
            }
        }
    }
    let retired =
        charge_scalar_collection_retirement_walk(request, forward.capacity, forward.items.len())
            .and_then(|()| {
                charge_scalar_collection_retirement_walk(
                    request,
                    backward.capacity,
                    backward.items.len(),
                )
            });
    drop((forward, backward));
    retired?;
    Ok(found.expect("two frontiers of a region meet within half its length"))
}
