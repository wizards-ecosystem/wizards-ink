# Graded problem catalogue

This directory is the checked evidence required by
[ADR-0068](../../docs/decisions/0068-leetcode-evidence.md). Each `*.json` record names one
Wizzy solution, the externally expected complexity, the complexity achieved by that
solution, the data-structure machinery it needs, and a reading comparison with Python and
Rust. A record may cover two categories only when it explains why the problem genuinely
exercises both.

The integration gate in
[`crates/wizc/tests/problems.rs`](../../crates/wizc/tests/problems.rs) discovers records
rather than enumerating filenames. It rejects missing metadata, unknown or uncovered
categories, orphan solutions, false `meets` grades, and unrecorded reading or bound misses.
It also checks canonical formatting and runs every test block on both backends. Complexity
grades remain structural reviews of the recorded algorithms; executing examples cannot by
itself prove an asymptotic bound.

`bucket_three` is empty when the language expresses the bound and the solution reads
comparably. A non-empty entry is evidence, not an automatic language change: it enters the
same triage process as the generated corpus.
