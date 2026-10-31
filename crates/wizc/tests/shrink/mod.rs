//! The smallest part of a generated input that still fails.
//!
//! A random test that reports the input it happened to generate reports a
//! puzzle: most of a hundred-statement program has nothing to do with why it
//! failed, and the reader has to find out which part does. Delta debugging
//! answers that mechanically (drop a chunk, ask whether it still fails, keep
//! the drop if it does) so what arrives is a bug report.
//!
//! Over *pieces* rather than lines or bytes, because a generator emits pieces:
//! a `for` statement is one thing it wrote, and half of one is never a program.
//! The predicate decides what counts, which is what keeps this shared: "the two
//! backends disagree" and "the formatter is not idempotent" are the same search
//! with a different question at the bottom.

/// The shortest prefix-closed subsequence of `pieces` that `fails` still
/// accepts.
///
/// Each pass tries dropping every chunk of one size; when a pass drops nothing,
/// the size halves, and the search ends after a pass at size one drops nothing.
/// A candidate that stopped being a valid program simply does not fail, so the
/// predicate needs no separate notion of validity, which is why every caller's
/// `fails` must answer `false` rather than panicking on nonsense.
pub(crate) fn smallest<T: Clone>(pieces: &[T], fails: impl Fn(&[T]) -> bool) -> Vec<T> {
    let mut kept = pieces.to_vec();
    let mut chunk = kept.len().div_ceil(2).max(1);
    loop {
        let mut dropped_any = false;
        let mut at = 0;
        while at < kept.len() {
            let end = (at + chunk).min(kept.len());
            let mut candidate = kept.clone();
            candidate.drain(at..end);
            if !candidate.is_empty() && fails(&candidate) {
                kept = candidate;
                dropped_any = true;
            } else {
                at += chunk;
            }
        }
        if !dropped_any {
            if chunk == 1 {
                return kept;
            }
            chunk /= 2;
        }
    }
}
