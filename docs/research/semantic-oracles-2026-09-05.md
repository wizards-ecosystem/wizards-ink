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

The pass boundaries now have explicit evidence limits:

| Boundary | Property to preserve | Current check and remaining scope |
| --- | --- | --- |
| Source to parsed/arena form | Source structure, literal meaning and evaluation order | Existing reconstruction/formatter checks and the bounded independent expectations; complete arena integrity remains open |
| Checked program to VM bytecode | Resolved calls, ordered evaluation, places and ownership metadata | Bound clean-program admission, structural validation and selected Core/scalar expectations; broader semantic elaboration remains open |
| Ownership optimization | Observable values, cleanup obligations and aligned metadata through instruction rewrites | Structural checks on both sides; independent relational ownership validation remains open |
| Bytecode to native code | Pointwise representation, values and entry/exit state | Existing admission checks and Cranelift structural verification plus independent scalar vectors; general native translation validation remains open |
| Portable serialization | The admitted scalar contract and its declared budgets | Existing portable image validation; its narrower instruction contract is not imposed on full VM bytecode |

## Combined preparation gate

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

G-023 still requires wider Core coverage, independent
ownership and primitive laws, the remaining metamorphic relations, per-pass semantic
properties and native translation validation. A successful structural check establishes
consistent representation, not semantic equivalence. A matching backend result alone
does not promote a law's evidence class.

Hosted CI and site runs at `493b199` failed before any job step ran. The inspected Windows
and site annotations cite the account billing/spending gate. These infrastructure results
add no platform test evidence; local runs retain their own source and tool identities.
