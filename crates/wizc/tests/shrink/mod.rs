//! The smallest part of a generated input that still fails, by delta debugging over the generator's pieces.
//! The predicate decides what counts, so "the backends disagree" and "fmt is not idempotent" share one search.

/// The shortest prefix-closed subsequence of `pieces` that `fails` still accepts.
/// The chunk size halves after a pass that drops nothing, and the search ends after such a pass at size one.
/// `fails` answers `false` on a candidate that is no longer a valid program, rather than panicking.
pub(super) fn smallest<T: Clone>(pieces: &[T], fails: impl Fn(&[T]) -> bool) -> Vec<T> {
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
