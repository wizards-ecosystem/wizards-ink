# Pattern binding ownership and alternative name sets

This packet binds the bounded implementation commit
`056b71c70a6c3a9e16afa5b1300d569c4a00b884` to base
`4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8`. It preserves the mechanical extraction
and the subsequent semantic repair as separate stages. The compiler checkpoint
contains ten live source files and one deletion. No publication is part of this work.

The pattern operation owns its binder mode, pending work and alternative frames.
Checker remains the sole registry for persistent state and transactions. Pattern
nominal selection and marked-input fallback keep their existing policies; expression
and probe scheduling, recovery analysis, syntax, exhaustiveness and linearity are
outside this patch. Removing the ambient binder field makes its lifetime local to
one operation, including partial work and unwind.

Spec 06 requires every or-pattern alternative to bind identical names. The repair
compares each alternative's observed name set in both directions and carries the
actual introduced or reused slot identities through nested alternatives. It reports
newly added names at their name spans and missing names at the offending alternative.
Nested alternatives forward their canonical observations once to the enclosing
alternative. This fixes both omissions and loss of inherited slot associations.

## Evidence

The canonical population is 951 committed embedded program files plus five explicit
multi-module graphs: three sealing graphs, a type import and ambiguous imported
variants. The input source bytes are unchanged and retain their Git path and SHA-256
separately from logical filenames. Standalone modules use `main.wzi`; graph module
filenames match their declared logical names. All 956 cases include syntax diagnostics
and every ModuleTables field, including exhaustive BodyInfo with param_bounds and
ClosureInfo. Prelude tables are included: 1,918 expanded table references. Identical
tables are stored once in each payload and referenced by index, retaining their full
JSON bytes.

| Stage | Complete payload SHA-256 | Bytes | Result |
| --- | --- | ---: | --- |
| Canonical base / mechanical extraction | `4101244f47deb53656c9357efb2486fca4b45f60b5a3b69063cf5e730a9a0717` | 2,196,177 | All 956 cases byte-identical |
| Canonical semantic repair | `fa89b344c94daf406d64825bb9c6ea4a4abe0e0bfecd321c6d5bab65b97c6764` | 2,196,349 | 955 cases identical; one diagnostic addition |

The existing `check/or_patterns_bind_consistently-02.wzi` gains only the missing-`n`
error at span 89..93. Its existing added-`m` error and unused-binding warning retain
their order. Every other field, syntax diagnostic and prelude table is identical.
New accepted/rejected regression inputs were run only after the repair and are
outside the frozen comparison population.

The original capture is retained unchanged. It used fixture basenames as logical
filenames, producing 962 unrelated module-filename diagnostics. The separately
corrected setup removes exactly those diagnostics and preserves genuine naming
errors in the source. The original common payload SHA is
`b4990ee9b6511d0b98ebba31c530596ce4e190fd0cb85127332bfdacef9f997e`.
This 956-case full-table population is distinct from historical 947-table and
953-hole-query comparisons.

Both stages passed `cargo fmt --all`, all-target Clippy with warnings denied and
`cargo test --locked`: phase 1 had 1,489 passed / 0 failed / 3 ignored; final had
1,496 / 0 / 3. The eleven focused owner tests and all 42 inference tests pass.
Coverage includes parameter-slot order and flags, local binder mode, partial and
nested transaction rollback, all 64 pairs of three-name subsets, compatible shared
types, child/field/completion diagnostic ordering, and accepted nested alternatives
on both tree and VM backends. The added 8,192-level right-nested ordinary-thread test
and the existing 20,000-level marked-path test use normal thread stacks.

The raw logs, source copies and hashes are retained. Captures temporarily installed
a test-only exhaustive serializer, then restored the checkout exactly; source-hash
maps before/after each successful capture match. Canonical base was captured
independently in a clean detached checkout; phase 1 used the immutable reviewed
source copies in a separate checkout. Root independently verified all 951 input
texts against base Git blobs and both final table and source identities. Tesla's
phase 1 assessment excludes the semantic repair; root's separate semantic review
covers that repair. All review records are retained under `review/`.

The first extraction capture did not compile because a test-only facade needed a
mutable receiver. The first full gate then caught the moved ADR comment's incorrect
relative link. Their logs and records remain alongside the corrected attempts.
The final successful gate applies to unchanged sources whose staged Git blobs were
checked against the ten frozen source hashes before committing.

## Reading and reproducing

Run `python verify.py` in this directory to verify every retained file, original
uncompressed digest, source copy, successful gate log and capture binding. Large JSON
payloads use deterministic gzip; identical payloads share stored bytes. `archive.json`
maps every original evidence filename to storage, original digest and byte count.
The archive digest is recorded outside this payload by its consumer.

To materialize the original evidence layout, run
`python verify.py --extract <new-empty-output-directory>`. The output directory must
not already exist. Extraction verifies the complete packet before writing. Original
scripts and full inputs are then available: `canonical/capture.py <label>` runs from
a separate compiler checkout and writes beside that script; `canonical/compare.py`
checks base, phase 1 and final payloads. Use a scratch copy of the extracted evidence
for reruns so the retained records remain unchanged. `prepare.py` regenerates the
original population from the exact base Git blobs; `canonical/prepare.py` preserves
those bytes while assigning canonical logical paths.

For phase 1, start a separate checkout at the base, restore the six source copies
listed in `phase1-gate-final/validation.json`, and remove its one listed deleted file.
The original immutable `phase1.patch` is retained as the reviewed unified diff.
For final, use the implementation commit. `final.patch` is also retained and passed
`git apply --check --reverse` against the final checkout. Temporary capture modules
must never be committed. Captured scripts are evidence tools; `extract.py` and the
standalone `alternatives.rs` draft are historical authoring aids, not reproduction
steps or authoritative final sources.

The host was Windows GNU with rustc 1.97.1. This packet does not establish other-host
CI or a wider launch gate. Ordered-vector membership and shared-slot lookup may be
quadratic in pattern width. No performance, allocation or cost-parity claim is made;
the continuation extraction changes allocation constants. There is no new source-size
limit, stack wrapper, public interface or language feature.
