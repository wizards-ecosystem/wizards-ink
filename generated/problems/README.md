# Graded problem catalogue

This directory is the checked evidence required by
[ADR-0068](../../docs/decisions/0068-leetcode-evidence.md). Each `*.json` record names one
Wizzy solution, the externally expected complexity, the complexity achieved by that
solution, the data-structure machinery it needs, and a reading comparison with Python and
Rust. A record may cover two categories only when it explains why the problem genuinely
exercises both.

The corpus runner in
[`crates/wizc/tests/corpus.rs`](../../crates/wizc/tests/corpus.rs) runs each solution
here on the VM and natively and compares it with its recorded output.
Schema-2 findings also carry premises: an `absent` compiler-inventory entry or a
complete source probe with the exact errors it must still produce. A language change that
closes a finding means the record needs review. Complexity grades
remain structural reviews of the recorded algorithms; executing examples cannot by itself
prove an asymptotic bound. A structural review expands every whole-value operation
(`concat`, `chars`, `slice`, `join`, sorting, hashing, and equality) at the point where it
appears, then accounts for its enclosing loops, recursion shape, and produced-output size.
Naming a standard operation does not make that operation constant-time, and converting a
value once is not equivalent to converting it for every visit.

`bucket_three` is empty when the language expresses the bound and the solution reads
comparably. A non-empty entry is evidence, not an automatic language change: it enters the
same triage process as the generated corpus.
