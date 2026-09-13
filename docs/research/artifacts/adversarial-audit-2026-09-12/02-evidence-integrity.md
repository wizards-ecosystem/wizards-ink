# 02. Evidence integrity

Severity: blocking for F2.1, high for the rest.

This project's documentation rules turn on evidence class: a guarantee keeps its
evidence, a caveat stays beside its claim, and a record's lifecycle label tells a
reader how far to trust it. Three defects in this change break that contract in
the same direction, by presenting unrun work as though it had been run.

## F2.1 `STATUS.md` publishes an unsubstituted template token

`STATUS.md` currently reads:

> the seven-target local fuzz qualification is `PENDING_FUZZ_REPORT_STATUS`

`STATUS.md` owns current state for readers and renders to the public site. A
template token there is not a caveat, it is a broken sentence that reads as a
value. The same token also sits at
`docs/research/compiler-budgets-2026-09-06.md:266`.

Fix by substituting the real result, or by stating in words that the
qualification has not been run. Do not leave the token in any of them.

The complete inventory, excluding the generated site copies and the two records
in F2.2 which are the subject of that finding:

| File | Tokens |
| --- | --- |
| `ROADMAP.md` | 2 |
| `STATUS.md` | 1 |
| `docs/research/compiler-budgets-2026-09-06.md` | 1 |

`ROADMAP.md` is the one most easily missed. Its G-024 row reads "Their final
source-bound local results are `pass` and `PENDING_FUZZ_REPORT_STATUS`". The rest
of that row is a model of honest status reporting, which makes the raw token in
the middle of it more jarring, not less.

Acceptance: `grep -rE 'PENDING_[A-Z_]{3,}' --include=*.md` returns nothing
outside the two records in F2.2, and each of the three files above states the
fuzz qualification's real status in prose.

## F2.2 Two records are cited as evidence while their evidence is empty

`docs/research/fuzzing-matrix-2026-09-10.md` and
`docs/research/wizards-os-scalar-handoff-2026-09-10.md` are new. Their evidence
tables are entirely unsubstituted. Report status, SHA-256 digests, source
manifest digests before and after, source stability, platform, Rust toolchain,
AFL and cargo-afl versions, and all seven per-target results are `PENDING_*`
tokens. The captured command output is the literal string
`PENDING_FUZZ_COMMAND_OUTPUT`.

Both are nonetheless already indexed in `docs/research/README.md` as
**implementation record** lifecycle, with "Biggest findings" columns written as
though results existed, and `STATUS.md` links the handoff as preparation for
qualification.

An implementation record is defined in that index as "evidence for a delivered
row". Neither record currently carries any evidence. Take one of two paths:

- Run the gates and substitute every token, keeping the digests the scripts
  produce. This is the intended path and the scripts exist to do it.
- Or relabel both index rows so a reader learns before opening them that no
  result has been captured, and rewrite the findings columns to describe what the
  records specify rather than what they found.

The closing caveat in the OS handoff record is well written and correctly makes
no gate, adapter, ABI, G-082 or Foundation Gate 1 claim. It should survive
whichever path is taken. The problem is above it, in the tables.

Acceptance: every row in `docs/research/README.md` describes what its record
actually contains, and no record labelled `implementation record` has an empty
evidence table.

## F2.3 `os_handoff_gate.py` has no job that runs it

`scripts/os_handoff_gate.py` is 1,976 lines, with a 1,406-line test suite. Its
unit tests do run, through `python -m unittest discover -s scripts` in CI. The
gate itself runs nowhere: no reference to it exists anywhere under
`.github/workflows/`.

The same change added CI jobs for the two sibling gates,
`compiler_memory_gate.py` and `fuzz_matrix.py`, both under the
`schedule || inputs.run_soak` condition. The omission of the third looks
accidental rather than decided.

Either add the nightly job beside `compiler-memory` and `fuzz`, or state in
`docs/research/wizards-os-scalar-handoff-2026-09-10.md` that the gate is run by
hand, naming who runs it and when. A gate nobody runs produces no evidence, and
its unit tests only prove that it would work if invoked.

Acceptance: the gate has a scheduled job, or the record says in words that it is
operated manually.

## Why these three belong together

Each one individually is small. Together they describe a change that wrote the
whole evidence apparatus (scripts, tests, records, index rows, status prose) and
then shipped it before running it once. The apparatus is good work. The claims
written against it are ahead of it, and the `PENDING_` tokens are where that gap
became visible rather than being the whole of it.

The repair is to run the gates, not to soften the prose, unless the owner decides
the qualification waits.
