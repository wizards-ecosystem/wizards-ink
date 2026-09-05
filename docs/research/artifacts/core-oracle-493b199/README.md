# Bounded Core oracle evidence

This packet retains the four-file patch `f06149e8d742791bdc87c79101f0521daf07f8a9397a45b95121b0c0730017ec`
against base `493b1996913a2d3c964a425b8e915bf53c929bb1`. It covers a reference for
observable callee/argument/index events, Boolean short-circuiting, ordinary value-result
returns, final disjoint-place values, and a preserved pre-call copy. It contains no
compiler binary or full compiler source tree. Root imports the patch separately and
preserves its scalar `P-PURE` index addition.

The Rust reference computes expectations before calling the compiler. It imports no
Wizzy AST, checker tables, lowering helper or runtime value implementation. The population
has 48 cases: all eight Boolean combinations, three return paths, and two disjoint
projection choices. Each case runs with operators and the specified `if` expansion on
the tree and VM backends: 96 observation rows and 192 ordinary executions. Full source
text, expected typed observations and exact output bytes are retained in every row.

The corrected focused test and final gate have byte-identical observations, SHA-256
`89bda66fb9658d3e165881166afcb788d318b15cfb15730b4dbe7e1be8d65d29`.
The focused suite passed three tests, including a hand-calculated early-return anchor
and population coverage. Required formatting, all-target Clippy with warnings denied,
and `cargo test --locked` passed: 1,506 passed, zero failed, three ignored.
The full-gate validation SHA-256 is
`dc7a7cc7e7940a3ea31e12e5eb18b014cefd40de8ae15c41b87583d7e313b8a6`.

The gate records hashes and stability for the four owned files. Its script also checks
that tracked compiler sources have no diff, but this packet does not contain a
contemporaneous complete compiler-input map or binary attestation. The base commit,
commands and bounded source identities are recorded; root's later combined gate is
separate evidence. The Core-index source copy here is the isolated patch's version,
not root's later composition with the scalar row.

## Sensitivity

A separate detached checkout inserted one wrong shared lowering rule:
`AmpAmp -> BinOp::Or` instead of `BinOp::And`. The accepted worktree was not mutated.
The independently computed expectation was retained before execution. Seed 3223543533
is an ordinary valid program with three false Boolean operands. Both backends agree
on a wrong extra `e:5` event, while all final values stay unchanged: packed 31,
`Ok(90)`, store `[[-21, 20], [30, 111]]`, and the original copy.
The oracle rejects that trace. The sensitivity command's exit 101 is intended evidence
that an inserted semantic error is detected; it is not a product failure. The exact
mutation patch, changed-file identities, expectation, actual observations and raw log
are retained. No historical crash or vulnerability input was used.

## Historical attempt and limits

The first focused attempt failed during checking: the template's trailing `uses io`
after a returned bare function type was parsed as a deferred function-type effect row.
No guest execution occurred for that rejected template. The corrected program evaluates
a block yielding `pack` as its callee and passes cleanly. Both attempts' source identities
and logs remain. The first template source was reconstructed by reversing that recorded
edit and verified against its original recorded SHA-256; unchanged source copies share
storage with the later attempt. Raw records and logs have not been rewritten.

This is a bounded observable abstraction, not a general evaluator for every Core term.
The reference computes pure delta arithmetic at a different silent point from the source;
its bounded total values make that difference unobservable. Disjoint writebacks commute:
the observations establish that both complete before the caller continues, not their
internal ordering. Current valid positional calls are covered. G-040 behavior, abnormal
unwind, native translation validation, WIR invariants, full Core coverage, performance,
and other-host CI remain outside this packet. The recorded host is Windows GNU,
rustc 1.97.1. No wider G-023 completion or public launch is asserted.

## Verification

Run `python verify.py` here. It checks the exact recursive file inventory, hashes and
uncompressed sizes, source/test joins, population counts, full-gate totals, and the
sensitivity relationship `tree == VM != oracle`. Only the root `archive.json` is excluded
from its own file inventory; a nested file with that name is an ordinary listed-or-rejected
file. Large JSON uses deterministic gzip and identical files share storage. `archive.json`
maps every original evidence filename to its exact retained bytes. The manifest digest
is kept outside its own payload by its consumer.

`python verify.py --extract <new-directory>` recreates the original evidence layout after
verification; the destination must not already exist. The retained `focused.py` and
`gate.py` scripts run from a scratch checkout with outputs under `target/core-oracle`.
Use a scratch extraction for reruns and preserve the retained packet. Verification itself
runs no compiler or retained code. Optional `--repository <checkout>` additionally reads
the base Git blob to verify the one-line mutation's before/after identities; that is a
readback at verification time, not a replacement for the original gate attestation.
