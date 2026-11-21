use crate::admission::{MeteredVec, charge_scalar_collection_retirement_walk};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::syntax::lexer::Lexed;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::is_trivia;

// Past this many inserted and removed tokens no alignment is attempted, and no token of the result counts as kept.
const MAX_EDITS: usize = 512;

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
    let mut prefix = 0;
    while prefix < n && prefix < m && before.same_kind(prefix, after, prefix) {
        request.work(1)?;
        kept.items[prefix] = Some(prefix);
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < n - prefix
        && suffix < m - prefix
        && before.same_kind(n - 1 - suffix, after, m - 1 - suffix)
    {
        request.work(1)?;
        kept.items[m - 1 - suffix] = Some(n - 1 - suffix);
        suffix += 1;
    }
    align_middle(
        request,
        before,
        after,
        (prefix, n - suffix),
        (prefix, m - suffix),
        &mut kept,
    )?;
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

// Myers' greedy forward search, keeping each round's diagonal frontier to walk the script back.
fn align_middle(
    request: &CompilerRequest,
    before: &Tokens<'_>,
    after: &Tokens<'_>,
    (low, high): (usize, usize),
    (start, end): (usize, usize),
    kept: &mut MeteredVec<Option<usize>>,
) -> Result<(), CompilerError> {
    let (old_len, new_len) = (high - low, end - start);
    if old_len == 0 || new_len == 0 {
        return Ok(());
    }
    let limit = (old_len + new_len).min(MAX_EDITS);
    let offset = limit + 1;
    let mut frontier = MeteredVec::new();
    for _ in 0..2 * limit + 3 {
        frontier.push(request, 0usize)?;
    }
    let mut history = MeteredVec::new();
    let mut found = None;
    'search: for round in 0..=limit {
        for k in 1 - round as isize..round as isize {
            history.push(request, frontier.items[index(offset, k)])?;
        }
        for k in (-(round as isize)..=round as isize).step_by(2) {
            request.work(1)?;
            let mut x = if k == -(round as isize)
                || (k != round as isize
                    && frontier.items[index(offset, k - 1)] < frontier.items[index(offset, k + 1)])
            {
                frontier.items[index(offset, k + 1)]
            } else {
                frontier.items[index(offset, k - 1)] + 1
            };
            let mut y = (x as isize - k) as usize;
            while x < old_len && y < new_len && before.same_kind(low + x, after, start + y) {
                request.work(1)?;
                x += 1;
                y += 1;
            }
            frontier.items[index(offset, k)] = x;
            if x >= old_len && y >= new_len {
                found = Some(round);
                break 'search;
            }
        }
    }
    let retired =
        charge_scalar_collection_retirement_walk(request, frontier.capacity, frontier.items.len());
    drop(frontier);
    retired?;
    let Some(edits) = found else {
        return charge_scalar_collection_retirement_walk(
            request,
            history.capacity,
            history.items.len(),
        );
    };
    let (mut x, mut y) = (old_len as isize, new_len as isize);
    for round in (1..=edits).rev() {
        request.work(1)?;
        // This round began from diagonals `1 - round ..= round - 1`, stored after the rounds before it.
        let base = (round - 1) * (round - 1);
        let earlier = |k: isize| history.items[base + (k + round as isize - 1) as usize] as isize;
        let k = x - y;
        let previous =
            if k == -(round as isize) || (k != round as isize && earlier(k - 1) < earlier(k + 1)) {
                k + 1
            } else {
                k - 1
            };
        let previous_x = earlier(previous);
        let previous_y = previous_x - previous;
        while x > previous_x && y > previous_y {
            request.work(1)?;
            x -= 1;
            y -= 1;
            kept.items[start + y as usize] = Some(low + x as usize);
        }
        x = previous_x;
        y = previous_y;
    }
    while x > 0 && y > 0 {
        request.work(1)?;
        x -= 1;
        y -= 1;
        kept.items[start + y as usize] = Some(low + x as usize);
    }
    charge_scalar_collection_retirement_walk(request, history.capacity, history.items.len())
}

fn index(offset: usize, k: isize) -> usize {
    (offset as isize + k) as usize
}
