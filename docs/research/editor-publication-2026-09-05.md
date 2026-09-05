# Atomic editor publication and Salsa migration, 2026-09-05

Editor updates now prepare every affected program before publishing source, checked
tables, revisions, buffer membership or the selected program. This preserves the
whole-revision contract in [ADR-0102](../decisions/0102-editor-buffers-are-program-inputs.md)
when a later preparation is abandoned. It is a prerequisite for G-024 cancellation
and compiler budgets; those limits remain unfinished.

The integration applies six reviewed editor files and ten disjoint Salsa migration
files to `f5da982e2f6def40273c5d3a704ab78b1b3710b4`. Both components were developed
against `7ae3565d3df32b781980f3793d98694a20127b96`; their exact preimages still matched
the newer checkout. The [component archive](artifacts/editor-salsa-components-7ae3565/README.md)
retains the isolated work, failed compile attempts, independent reviews and original
dependency PR history. The [combined record](artifacts/editor-salsa-combined-f5da982/README.md)
binds the actual source composition and validation.

## One publication boundary

`PreparedSessionEdit` exclusively borrows its session and owns a checked candidate.
Its consuming commit publishes the prepared state; dropping it leaves the published
assembly and revision unchanged. Each fixed module graph reuses active and spare
source/module inputs and two program identities. Candidate program membership is
rebuilt from the current active handles, so a discarded edit to another module cannot
leak into a later candidate. Unchanged modules retain the exact analysis identity
bound by [ADR-0100](../decisions/0100-only-bound-clean-programs-execute.md).

The service stages anchors, graph reloads and incremental preparations under one
exclusive owner. Its buffer guard restores the exact previous text, spelling and
position on an ordinary failure. All fallible loads, queries and admission checks
precede publication. Revision mapping, membership and selection are prepared before
the first commit. Open, edit and close use this same mechanism.

Private query caches and actual work counters can advance during discarded
preparation. Two input identities per module are a handle bound, not a byte ceiling,
cache-memory measurement, panic-containment guarantee or concurrent-reader protocol.
No arbitrary resource threshold or cancellation channel is introduced by this slice.

Eight new tests cover abandoned and committed candidates, unchanged/missing inputs,
32 alternating edits with bounded input reuse, complete fresh-table comparisons,
graph-refresh revisions, shared-buffer rollback, open/close anchors and selection,
and graph reload plus incremental edits in both orders. They live in
`crates/wizc/src/api/edit/tests.rs` and `crates/wzi/src/queries/edit/tests.rs`.
Existing incremental and service tests remain unchanged.

## Dependency and feature integration

Salsa 0.28.2 requires an API migration beyond the dependency-only PR. Explicit copy
getters and cloned `Arc` query returns preserve the existing owned Rust signatures.
Ordinary static output retention replaces the removed Update derives and old unsafe
query options. Equality and `no_eq` policies, query bodies and counters are retained.
The lockfile changes follow the selected package metadata; the independent review
checks the inspected upstream files against their crate checksums.

Review caught two editor integration defects outside the default test selection.
The service's new preparation path bypassed the existing `query.edit` profiling
sample; moving that one sample to shared preparation restored coverage. The profiling
example's attributed module inclusion then exposed a wrong child-module resolution
at compile time. Explicit module paths select the same service and tests from both
crate roots. The original default-gate success and later compile failure remain
separate observations. Neither acceptance assertions nor service implementations were
duplicated to resolve them.

## Combined validation

The Windows GNU integration gate passes formatting, locked all-target Clippy and
the complete Rust suite: **1,526 passed, zero failed, three existing ignored tests**
across 67 result groups. Feature-enabled Clippy, the existing ordinary-thread protocol
acceptance, and Rust 1.95 checks with default and profiling features also pass. All
1,555 compiler inputs remain identical before and after every command, with aggregate
`e934e7ea5e181f85ee669c2525327cb98ce6d6a50db0bfcc6d09b7adac74cadd`.

The [fresh algorithm run](../../evals/leetcode/results/editor-salsa-reviewed82-2026-09-05.json)
passes 82 files and 390 test blocks per backend at 120 seconds per process on that
same source map. All 328 processes succeed. The
[audit report](../../evals/leetcode/REPORT.md#latest-complete-preparation-run) and
dated manifest retain its binary identity and earlier observations; 68 catalog
implementations, original-task fidelity and comparative grades remain unfinished.

The inspected hosted CI/site runs for the preceding `f5da982` checkpoint contain
14 jobs and zero executed steps. GitHub's annotations cite account payment/spending
restrictions. Those refusals supply no Linux, macOS or Windows MSVC validation for
this integration. Profiling acceptance supplies site coverage, not new stack-use
measurement. The dependency PR's original failed build is likewise historical
evidence. This work declares no Foundation gate, baseline, release or public switch.
