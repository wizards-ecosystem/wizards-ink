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
categories, orphan solutions, regression below the established 36-record evidence floor,
false `meets` grades, and unrecorded reading or bound misses.
Schema-2 findings also carry executable premises: an `absent` compiler-inventory entry or a
complete source probe with the exact errors it must still produce. A language change that
closes a finding therefore fails this gate until the record is reviewed. The gate also
checks canonical formatting and runs every test block on both backends. Complexity grades
remain structural reviews of the recorded algorithms; executing examples cannot by itself
prove an asymptotic bound. A structural review expands every whole-value operation
(`concat`, `chars`, `slice`, `join`, sorting, hashing, and equality) at the point where it
appears, then accounts for its enclosing loops, recursion shape, and produced-output size.
Naming a standard operation does not make that operation constant-time, and converting a
value once is not equivalent to converting it for every visit.

`bucket_three` is empty when the language expresses the bound and the solution reads
comparably. A non-empty entry is evidence, not an automatic language change: it enters the
same triage process as the generated corpus.
