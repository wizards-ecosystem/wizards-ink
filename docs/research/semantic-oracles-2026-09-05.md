# Independent semantic checks, 2026-09-05

G-023 adds evidence independent of the shared compiler and runtime assumptions behind
backend agreement. This work follows the completed checker-owner checkpoint
`493b1996913a2d3c964a425b8e915bf53c929bb1` and continues the methods assigned by the
[interrupted audit integration](audit-suite-integration-2026-09-05.md). It changes no
language law and does not close G-023 or the Foundation gate.

## Integer expectations

The [vector generator](../../scripts/scalar_oracle_vectors.py) computes 828 successful
results for 20 operations using Python's arbitrary-precision integers. Its reference is
[the Int contract](../spec/03-types.md): division truncates toward zero and remainder
is `a - quotient(a,b) * b`. The committed
[vectors](../../crates/wizc/tests/fixtures/scalar-oracle.json) are inputs to the Rust
tests; the compiler never supplies an expected answer. CI regenerates the exact bytes
with `python scripts/scalar_oracle_vectors.py --check`.

The population consists of 165 binary arithmetic cases, 98 division/remainder cases,
486 comparisons and 79 unary/immediate cases. It covers selected small signed products,
zero, both Int endpoints, adjacent comparison values, large exact multiplication,
both divisor signs, and constant operands on each relevant side. Every argument and
successful arithmetic result fits signed 64 bits. This slice excludes trapping results,
answering operations, bit operations and Float.

The [integration test](../../crates/wizc/tests/scalar_oracle.rs) requires clean parsing
and checking, then compares tree and VM output separately with the fixed expectations.
On native targets, all 20 named functions must lower completely, and every direct native
result must match its typed expected value. VM fallback cannot satisfy that test.
This is finite native conformance evidence; it does not establish translation validity
for arbitrary native regions.

Independent review recomputed all 828 results with exact rational truncation and integer
arithmetic, checked their input/result bounds and distinct operation/argument keys, and
inspected native admission and fallback behavior. Formatting, all-target Clippy and the
full local Rust gate pass with 1,505 tests and three existing ignored tests. The
[scalar evidence packet](artifacts/scalar-oracle-493b199/README.md) retains source identity,
reviews and logs, including an initial failed documentation-index check and its corrected
rerun. The archive recounts failed as well as successful test groups; the first wrapper's
partial successful-group count is not a whole-run result.

## Observable Core transitions

The [Core reference](../../crates/wizc/tests/core_reference/mod.rs) owns its Boolean
control, call phases, scalar locals, fixed projections and record/list store. It imports
no compiler AST, checker, lowering or runtime value helpers. The
[harness](../../crates/wizc/tests/core_oracle.rs) computes an expectation before invoking
the compiler and compares each backend separately with its exact output.

The 48 cases combine all eight Boolean inputs, three ordinary return paths and two
projection choices. Operator and conditional spellings give 96 programs and 192 backend
executions. Observable events check callee evaluation, ordinary argument order, skipped
Boolean operands and one evaluation of each place index. Final values check fallthrough,
early `Ok`, ordinary `Err`, both inout destinations and an unchanged pre-call copy.
The rule links are in the [Core index](../formal/core-index.md).

The [Core packet](artifacts/core-oracle-493b199/README.md) retains those observations and
a separate sensitivity experiment. In an isolated checkout, one shared Boolean-lowering
mapping was deliberately changed. The first valid seed produced equal tree/VM outputs
with an extra right-operand event; the independent expected trace rejected both. Expected
bytes existed before that run. This is successful sensitivity evidence, with the
intentionally failing command retained separately from the passing product gate.

This model covers the selected observables, not every silent surface step: total finite
delta arithmetic occurs at a different unobservable point in the reference. The disjoint
writebacks commute, so their final state establishes completion before continuation,
not internal ordering. Abnormal unwind, G-040's later call behavior and full Core remain
outside this slice. The isolated full gate passes 1,506 tests; its original stable-source
record covers the four owned files and is not a whole-compiler input attestation.

## Bytecode structure at the ownership pass

The [private validator](../../crates/wizc/src/vm/verify.rs) runs before and after memory
optimization. It checks body/register metadata alignment, referenced pools and body maps,
explicit registers and operand windows, local roots/captures, cleanup and writeback
references, branch targets and the separate unwind metadata. An exhaustive opcode match
requires each new instruction to name its structural checks. Failures return an internal
bytecode-invariant error with body and instruction context.

The validator preserves existing representation contracts: empty operand windows,
end-of-body branch targets and masks with omitted trailing false bits remain valid.
Nominal field/type facts, dynamic capture arity, definite initialization, scope balance
and the truth of resource/scalar metadata require further checks. Repeated traversal of
pooled paths and plans has unmeasured cost. No allocation decision or instruction is
rewritten by validation.

The [validator packet](artifacts/bytecode-validator-493b199/README.md) retains seven new
tests and the 1,510-pass isolated full gate. Its original CRLF test-source bytes remain
available beside the normalized patch; the combined gate below uses canonical LF.
Metadata refusal tests do not execute the altered bytecode. Existing classified programs
exercise defaults, generic calls, closures, places, resources, tasks and loops.

## Ownership-pass relational checks

The next slice follows committed `7ae3565` with a test-only reference that imports only
`std`. Its deep values, ownership claims and borrowed-owner generations are independent
of WIR, runtime `Value`/`Heap`, checking and production liveness helpers. A separate
adapter interprets 24 valid, acyclic WIR inputs before and after the actual memory pass;
both observations must equal direct expectations fixed before optimization. Structural
validation surrounds the pass. Constructed WIR is interpreted only by this model.

The population covers eight snapshot/replacement cases, four transfer chains, two stable
and two replaced projection owners, four asymmetric diamonds and four normal cleanup
cases. Coverage requires all seven selected copy-to-transfer rewrites, stable borrowing
and executed releases on both branch-edge directions. Each run checks unique live
ownership and complete resource disposition. Internal release timing is separate from
the ordered guest close trace. Four ordinary source substitutions independently check
snapshot values, reverse cleanup and runtime reclamation on tree and VM.

The [memory-oracle packet](artifacts/memory-oracle-7ae3565/README.md) retains the isolated
1,513-pass gate on base `493b199` plus the accepted validator overlay, its full stable
1,545-input maps, and root's independent recomputation of all 24 expected values and
close traces. These original inputs are distinct from the later root composition.
A standalone symbolic sensitivity check changes one copied reference instruction stream
from copy to move. The original snapshot anchor succeeds; the altered stream reports the
predetermined missing-owner read. It runs no production-pass mutation or runtime RC code.

This finite model admits Copy aggregates and returns, plus whole opaque resource inputs
that close normally. Resource-bearing construction and returned resources are excluded.
Dead borrowed slots are checked when read; releasing an empty slot is allowed. Constructor
windows are disjoint. Calls, loops, captures, abnormal cleanup, physical refcounts,
allocation reuse, native execution and general ownership preservation remain open.

## Pass boundaries

The pass boundaries have explicit evidence limits:

| Boundary | Property to preserve | Current check and remaining scope |
| --- | --- | --- |
| Source to parsed/arena form | Source structure, literal meaning and evaluation order | Existing reconstruction/formatter checks and the bounded independent expectations; complete arena integrity remains open |
| Checked program to VM bytecode | Resolved calls, ordered evaluation, places and ownership metadata | Bound clean-program admission, structural validation and selected Core/scalar expectations; broader semantic elaboration remains open |
| Ownership optimization | Observable values, cleanup obligations and aligned metadata through instruction rewrites | Structural checks and 24 independent relational cases on both sides; broader ownership preservation remains open |
| Bytecode to native code | Pointwise representation, values and entry/exit state | Existing admission checks and Cranelift structural verification plus independent scalar vectors; general native translation validation remains open |
| Portable serialization | The admitted scalar contract and its declared budgets | Existing portable image validation; its narrower instruction contract is not imposed on full VM bytecode |

## Current combined ownership-oracle gate

The five accepted memory-oracle files apply to committed `7ae3565` without changing
their reviewed bytes. Formatting, all-target warning-denying Clippy and the full Rust
gate pass with 1,518 tests, zero failures and three existing ignored tests. All 1,551
compiler inputs are identical in the retained before/after maps. The optional
`stack-profile` all-target Clippy check also passes on those inputs. Memory expectations,
observations and coverage exactly match the isolated capture; the 96 Core rows still
match the earlier combined capture.

The [ownership composition packet](artifacts/memory-oracle-combined-7ae3565/README.md)
retains those joins, raw logs and the independent acceptance readback. The
[fresh portfolio run](../../evals/leetcode/results/memory-oracle-reviewed82-2026-09-05.json)
uses those same 1,551 inputs and a newly built release executable. All 82 unchanged
programs pass, with 390 test blocks per backend and 328 successful case processes.
These local Windows GNU results establish the recorded preparation composition; they
do not close the broader semantic, platform or Foundation obligations.

## Earlier Core/scalar/validator combined gate

The combined source passes formatting, all-target warning-denying Clippy and 1,515 Rust
tests, with zero failures and three existing ignored tests. All 1,548 recorded compiler
inputs remain unchanged through Clippy and tests. The 96 Core observation rows exactly
match the isolated passing capture. These are local Windows GNU checks of base `493b199`
plus the recorded three slices; they are not an immutable release-candidate declaration.

The [combined packet](artifacts/semantic-oracles-combined-493b199/README.md) joins the
three component patches to that compiler-input map, retains the combined logs and
independent readbacks, and records the passing all-target `stack-profile` Clippy check.
The [fresh audit run](../../evals/leetcode/results/oracles-combined-reviewed82-2026-09-05.json)
uses the same 1,548 inputs and passes all 82 files with 390 test blocks per backend.
Its build, source reviews and reconciliation remain separate from the finite independent
compiler-law expectations. The current catalog still has 68 absent implementations;
original-contract fidelity and comparative grading remain open.

## Work still required

G-023 still requires wider Core coverage, broader independent
ownership and primitive laws, the remaining metamorphic relations, per-pass semantic
properties and native translation validation. A successful structural check establishes
consistent representation, not semantic equivalence. A matching backend result alone
does not promote a law's evidence class.

Hosted CI and site runs at `493b199` and pushed `7ae3565` failed before any job step ran.
The inspected Windows and site annotations cite the account billing/spending gate. The
later readback is retained in the ownership composition packet. These infrastructure
results add no platform test evidence; local runs retain their source and tool identities.
