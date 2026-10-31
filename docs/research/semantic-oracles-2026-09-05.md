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

## Work this record began with

On 2026-09-05 G-023 still required wider Core coverage, broader independent ownership and
primitive laws, the metamorphic relations, per-pass semantic properties and native
translation validation. The later sections deliver them: the five
[metamorphic relations](#metamorphic-relations-2026-10-02) on the tree walker, the VM and
the native-enabled VM, the
[wider Core references and complete native domain](#2026-10-09-wider-core-references-and-complete-native-domain),
the [isolated controls](#2026-10-09-suspension-observations-and-isolated-controls) at every
ladder level, and the per-pass contracts in the
[pass-contract table](../design/compiler-architecture.md#pass-contracts). The
[2026-10-24 section](#2026-10-24-current-coverage-and-a-rerun-source-level-control) states
current coverage and reruns the source-level control. A successful structural check
establishes consistent representation, not semantic equivalence. A matching backend result
alone does not promote a law's evidence class.

Hosted CI and site runs at `493b199` and pushed `7ae3565` failed before any job step ran.
The inspected Windows and site annotations cite the account billing/spending gate. The
later readback is retained in the ownership composition packet. These infrastructure
results add no platform test evidence; local runs retain their source and tool identities.

## Whole-register initialization, 2026-09-08

The bytecode validator now checks definite initialization before and after ownership
optimization: a register read must have an initialized whole slot on every reachable
incoming path. This is `implemented` dataflow validation under the first level of
[G-023's validation ladder](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface).
It extends the earlier structural boundary without establishing semantic equivalence or
closing G-023, M1 or the Foundation gate. The
[pass contracts](../design/compiler-architecture.md#pass-contracts) keep their existing
preconditions and evidence boundaries; the earlier dated results above remain historical.

The [analysis](../../crates/wizc/src/vm/verify/initialization.rs) traverses reachable
control-flow blocks with a worklist. Each block receives only the initialization facts
common to all incoming paths, including backward edges. Entry initializes parameter
registers only; frame capacity, cell declarations and unwind metadata do not initialize
other slots. Unreachable instructions still receive structural validation. Refusal uses
the existing internal bytecode-invariant error with the body and instruction position.

An exhaustive opcode match follows reads, writes and consuming operations in execution
order. Aggregate and call operand windows consume their slots, while concatenation reads
its window. Local closure captures are checked in capture order. Dynamic place indices,
keys and slice operands must remain initialized when read, including after an earlier
operand or root has been consumed in the same instruction. An empty-slot release is
permitted and creates no initialization fact.

Slot state also distinguishes cells that have actually been created from registers merely
declared to hold cells. Parameter cells exist at entry; root stores create other declared
cells. A take or release preserves an existing cell slot, while a plain slot is consumed.
Borrowed-slot facts account for projection operations that retain a borrowed source;
transfers preserve those facts, copies materialize a value, and overwrites clear them.
At a join, a definite cell or borrowed-slot fact survives only when every incoming path
has it. Possible cells are also tracked: a destination that might be a cell cannot
establish a borrowed-slot fact, because writing into a cell materializes the value.
These facts describe slot behavior, not whether a borrowed owner remains valid.

Calls check `inout` seating, which takes each destination place into its argument slot,
before checking and consuming the complete argument window. Ordinary arguments still
require their own initialized values. Every direct named call also requires its callee's
writeback parameters to remain initialized at explicit returns and implicit body exits;
each parameter has only one writeback destination. On a normal return, writebacks check
their destination places before the call result initializes its register. Cleanup consumes
the owners named by its plan; its scratch register is neither an input value nor
guaranteed to be initialized afterward, because cleanup need not make a close call. A
possible close call clears a borrowed scratch fact. This does not check whether the plan lists every cleanup obligation
or preserves its required order.

The [fixtures](../../crates/wizc/src/vm/verify/initialization/tests.rs) pair valid bytecode
with refusals for missing initialization across joins, backward edges, transfers,
constructor windows, calls, captures, places and cleanup. They also cover cells,
borrowed-slot transitions, unreachable operands, empty releases and register bitsets
spanning machine words. A checked source fixture exercises repeated local arguments
through the production ownership pass.

The [sensitivity packet](artifacts/bytecode-initialization-f5811db/manifest.json)
binds base `f5811db` to the exact three-file compiler/test patch, its source hashes, the
Windows GNU toolchain and both control logs. All 40 verifier tests pass on that patch.
In the same isolated checkout, changing the ownership pass to take a borrowed local
without its last-use protection makes the repeated-argument fixture fail compilation:
body 1, instruction 5 reads a register that is no longer initialized. The fixture's
expectation is unchanged, and the altered bytecode is never executed. The deliberately
failing test is retained separately from the passing control. Production ownership
rewrites are unchanged by this slice.

The final Windows GNU working tree passes `cargo fmt --all -- --check`, both
`cargo clippy --all-targets --locked -- -D warnings` and its `--features stack-profile`
configuration, and `cargo test --locked --no-fail-fast`: 2,023 passed, zero failed and
three existing soak tests ignored. Documentation checks pass, including
`pnpm --dir site check` and `node scripts/generate_agent_reference.mjs --check`.
The site command reports the host's Node 22.13.1 below its declared engine range,
but its tests and Astro checks complete successfully. These working-tree results are
separate from the isolated controls retained above; they add no hosted-platform evidence.
The commit-only change-contract checker was not run: this slice is uncommitted and no
owner-supplied contract was provided. The implementation diff was reviewed from `f5811db`.

The admitted property is whole-register initialization. Dynamic capture contents and
arity, field or element initialization, borrowed-owner validity, owner disposition, scope
balance, cleanup completeness, value types, pointwise representation facts and semantic
preservation remain outside it. Resumed REPL entry state is not independently validated
by this ordinary-frame analysis. In particular, a retained cell or aggregate slot says
nothing about a moved payload inside it. The analysis adds no budget controls; its
allocation cost and convergence work have not been measured by this slice. Wider
independent references and bounded native translation validation remain separate G-023
work.

## Local borrowed owners and argument snapshots, 2026-09-08

The ordinary-frame validator now rejects reads through local borrowed slots after an
owner is replaced or consumed. This is `implemented` dataflow validation at the existing
boundaries before and after ownership optimization. It extends the initialization chunk
committed as `ce56921`; that chunk's dated working-tree results above remain historical.
This slice advances G-023 without closing its semantic-preservation or wider Foundation
gates.

The investigation found a source-level value-semantics defect, retained in the
[argument regression](../../crates/wizc/tests/fixtures/embedded/programs/run/ordinary_arguments_snapshot_before_later_inout_and_callback_mutation-01.wzi). In
`first(x, bump(&x))`, where `x` starts at 1 and `first` returns its first argument,
the VM returned 2 while the tree walker returned 1. A later argument that invoked a
callback mutating captured `x` reproduced the same disagreement. Lowering borrowed the
first local before evaluating the remaining arguments, then seated it in the call
window afterward. The later read observed the replacement value, contrary to
[argument value semantics](../spec/02-bindings-and-mutation.md#value-semantics).

Ordinary argument lowering now takes its snapshot when the argument is evaluated.
The ownership pass may replace a load with a borrow when a straight-line stability check
follows moves into argument registers to a direct call. Branch entries, intervening call
instructions, cell owners, consuming owner uses and owner replacement prevent that
rewrite. Stable repeated arguments retain their borrowing optimization. Projection
borrowing requires the first projection to be the loaded temporary's final use and
excludes branch entries. A first projection therefore cannot license a later read after
owner replacement. Unproved shapes keep their explicit copies. No language decision or pass preservation
obligation changes.

Projection borrowing reuses the ownership pass's existing liveness result instead of
solving it again. The intervening rewrites preserve the solver's use/definition
transfer function: `TakeLoad` adds an owner definition while retaining that owner as a
use. Instruction positions and control flow remain unchanged. The projection check
still rebuilds instruction flow records because it needs the new owner definitions.

The [slot analysis](../../crates/wizc/src/vm/verify/initialization.rs) uses the same
opcode transfer and control-flow worklist for initialization and borrowed provenance.
[Provenance](../../crates/wizc/src/vm/verify/borrows.rs) records possible local dependencies,
including intermediate borrowed slots, and whether any dependency became stale. Joins
retain every possible dependency, including a borrowed alternative beside an owned
value. Reinitializing the same register, even at the same instruction on a later loop
iteration, does not repair an earlier borrow. Copies and materialization detach values;
raw slot transfers retain dependencies. Dead stale slots may be released or overwritten.
Only slots with provenance occupy the sparse fact map. Slots known to be owned add no
entry; non-cell parameters carry possible external provenance until materialized.

Constant and test entries must declare zero parameters, matching the arguments their
runtime entry points supply. Named-call summaries record which incoming parameters can
be returned as raw borrowed slots and which must be owned. Body analysis repeats until
these summaries stop changing, including recursive calls. Every raw argument's
dependencies must survive collection of the complete caller window before callee
parameter cells materialize their values. Returned external borrows are mapped back to
the caller's owners; a return cannot carry a dependency on its retiring frame. Cleanup,
consuming iteration, local shared-capture sources, pending-call cleanup and writeback
extraction impose owned-slot requirements. The summaries propagate those requirements
to direct callers.

Cell payload replacement invalidates dependent borrows even when the cell itself remains
initialized. Calls, potentially displaced map cleanup, nonempty cleanup plans, scope
completion, spawning and scheduling backedges conservatively invalidate dependencies on
possible cells. Unknown function-value and builtin calls apply this check after `inout`
seating and before reading the callee and ordinary argument slots, because a blocking
call can retain and reread those slots after suspension. Copies into definite cells
materialize before replacing the destination payload. The
validator follows operand order for paths, captures and aggregate construction as well
as calls. Refusal retains the existing body and instruction context, before malformed
bytecode can execute.

The [borrow fixtures](../../crates/wizc/src/vm/verify/borrows/tests.rs) pair stable owners
with stale, consumed, cyclic or escaping alternatives, including joins, loops, cells,
cleanup and recursive call summaries. Five earlier initialization fixtures now
materialize their final read before returning: their initialization assertions and
refusal positions are unchanged, while their formerly local borrowed returns would
violate the newly checked lifetime. Source regressions cover later `inout` mutation,
callback mutation, labeled list arguments and failure in a later argument before the
callee starts. The independent ownership model also compares two projections separated
by owner replacement against its own value expectation.

The [sensitivity packet](artifacts/bytecode-borrows-ce56921/manifest.json) retains the
exact 15-file compiler/test patch against component base `ce56921`, source hashes,
Windows GNU toolchain and both control logs. The original task base remains `f5811db`.
All 111 VM library tests pass in the isolated positive control. Removing only the
projection pass's owner-definition barrier makes the unchanged ownership-model test
fail at postoptimization validation: body 0, instruction 3 reports that a borrowed slot
no longer retains its original live owner. The model never executes that malformed
output. The mutation is confined to the isolated negative control; the production guard
remains in place.

The final Windows GNU working tree passes `cargo fmt --all`, both
`cargo clippy --all-targets --locked -- -D warnings` and its `--features stack-profile`
configuration, and `cargo test --locked --no-fail-fast`: 2,062 passed, zero failed and
three existing soak tests ignored. Documentation checks pass, including
`pnpm --dir site check` and `node scripts/generate_agent_reference.mjs --check`.
The site command reports the host's Node 22.13.1 below its declared engine range,
but its tests and Astro checks complete successfully. These local results add no
hosted-platform evidence. The commit-only change-contract checker was not run because
no owner-supplied contract was provided. The cumulative implementation diff was reviewed
from original task base `f5811db`.

This admitted property concerns local whole-slot borrowed owners in ordinary WIR-M
frames. The validator conservatively rejects local borrowed returns even when a
particular caller's writeback would materialize that return. It does not establish
dynamic capture contents or arity, payload initialization, complete owner disposition,
scope balance, ordinary unwind-plan correctness, native representation ownership,
resumed REPL entry state or semantic equivalence. Pending-call plans identify cleanup
owners at an instruction; this check does not establish that a plan is complete. The
ordinary unwind register union does not supply pointwise cleanup evidence. Sparse storage
omits slots known to be owned, but this slice adds no analysis budget and establishes no
large-program cost bound.

## Place holes and capture windows, 2026-09-13

The ordinary-frame validator now rejects a read, projection or transfer of a place that an
earlier instruction on the same path left as a hole, and a closure whose capture window does
not cover every capture its body uses. Both are `implemented` checks before and after
ownership optimization under the first level of
[G-023's validation ladder](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface).
They extend the local borrowed-owner slice above without establishing semantic equivalence or
closing G-023, M1 or the Foundation gate. The earlier dated results remain historical.

A hole is a place whose value an instruction physically moved out and replaced with unit:
`TakePlace` at its root and path, `TupleWrite` at its source tuple's field path, and
`IterTake` at the element under the iteration cursor. A feasibility survey compiled the
547 of the 988 embedded fixture programs that check on their own and found these three families, plus refills
through place writes and whole stores, distinguishable in the instructions alone. The
[place analysis](../../crates/wizc/src/vm/verify/places.rs) runs inside the existing
[slot worklist](../../crates/wizc/src/vm/verify/initialization.rs) and evaluates each
instruction against the slot facts that precede it; an initialization or borrow refusal at
the same instruction keeps priority.

Each local register and capture carries the hole paths it may contain. Joins take their
union, so a hole is filled only when every incoming path filled it, including backward edges.
Field steps compare exactly. An index or key step records its register until that register
changes, after which the step names an unknown element; a slice step is always unknown.
A read or transfer that may reach a hole is refused, a disjoint field is readable, and
projecting an enclosing value carries the hole into the result. A place write refills a hole
only when its path exactly covers the hole, and refuses a write that would walk through one.
Copies and moves carry holes with the value. Release and cleanup dispose of a holed owner
without reading it, and an `inout` writeback cannot hand a hole to its callee.

Consuming iteration records which elements may be gone rather than one hole per element.
After `IterTake` at a cursor register, the elements up to and including that cursor may be
taken; `IncrementInt` on the cursor narrows the fact to the elements before it, and
`IterAdvance` preserves it because the cursor never moves backward. Any other write to the
cursor forgets the prefix. A later take must be at the recorded cursor with nothing past it
taken, a length or variant test may still inspect the collection, and any other whole read
is refused. The fact is derived from instruction semantics, not from the lowering that
emitted the loop.

A hole in a register that may be a cell, or in a capture, is visible to other bodies that
share the cell. The check therefore refuses such a hole wherever other code can run: calls,
default and constant bodies, spawning, scope completion, backward jumps and cursor
increments, nonempty cleanup, displaced map cleanup, returns, panics and body exits. This
mirrors the cell invalidation points the borrow analysis already uses.

Capture-window containment is structural. The validator records the highest capture index
each body names through a capture root or an inherited closure capture, and every `Closure`
instruction must build a window at least that long. This is containment, not arity equality:
`Body` declares no capture count, so a window longer than the body's uses is admitted. A
closure value that survives a REPL recompilation is dispatched through its source site to a
body in a later `Program`, which one program's validation cannot see.

The [place fixtures](../../crates/wizc/src/vm/verify/places/tests.rs) pair valid bytecode with
refusals across disjoint and repeated fields, walks through a hole, joins, backward edges,
consuming-iteration cursors, `inout` writebacks, dynamic indices, tuple-assignment sources,
capture holes, capture windows including inherited captures, cell holes and cleanup. A
checked-source fixture compiles mutating iteration, a disjoint field read during mutating
iteration, and tuple assignment through the production ownership pass. Three earlier
initialization fixtures now end with a read the new property admits: consuming iteration
tests the retained collection's length, a place take reads a disjoint field, and a tuple
assignment takes a field leaf instead of its whole source. Their assertions, invariants and
refusal positions are unchanged.

The [sensitivity packet](artifacts/bytecode-places-0f3049a/manifest.json) binds base
`0f3049a` to the exact candidate patch, source hashes, Windows GNU toolchain and both control
logs. The code commit is `331faf0`. All 123 VM library tests pass in the isolated positive
control. In the same isolated checkout, removing only the per-element commit that mutating
iteration emits before it advances its cursor makes the unchanged checked-source place
fixture fail compilation: validation of body 0, instruction 6, reports that a place read
reaches an unfilled hole. The altered lowering is refused before optimization, and its
bytecode is never executed. The deliberately failing test is retained separately from the
passing control, and the production lowering and ownership pass are unchanged in the
candidate.

The final Windows GNU working tree passes `cargo fmt --all -- --check`, both
`cargo clippy --all-targets --locked -- -D warnings` and its `--features stack-profile`
configuration, and `cargo test --locked --no-fail-fast`: 2,789 passed, zero failed and
three existing soak tests ignored. Documentation checks pass: `node scripts/check.mjs` from
`site/` and `node scripts/generate_agent_reference.mjs --check`. These local results add no
hosted-platform evidence. The change-contract checker is run by the integrator, not by this
slice; the cumulative diff was reviewed from base `0f3049a`.

The admitted properties are place-hole initialization for `TakePlace`, `TupleWrite` and
consuming iteration, and capture-window containment, in ordinary WIR-M frames. Several
properties need explicit moves in the bytecode and remain outside:

- Owner disposition. It needs exact owner facts at every instruction and the trap-site
  cleanup plans inside `Program`. **Note, 2026-09-22:** the trap-site plans are now inside
  `Program` ([below](#program-owned-abnormal-exit-plans-2026-09-22)); the exact owner
  facts are still missing, and ADR-0145's later migration steps deliver them.
- Partial moves out of locals. They lower as a copying `Load` followed by a projection, and
  only a cleanup plan's moved paths record them.
- Declared capture arity.

Taking a capture's whole value with `TakeLoad` or a moving closure capture is not modeled as
a hole; the survey found neither produced. Resumed REPL entry state, native representation
facts and semantic preservation also remain outside. Dynamic indices are compared by
register, not value, so a valid program that refills an element through a different register
holding the same index would be refused. The analysis adds no budget controls, and its
allocation and convergence cost has not been measured.

## Program-owned abnormal-exit plans, 2026-09-22

The validator now checks the plan table that [ADR-0147](../decisions/0147-an-abnormal-exit-plan-follows-the-frame.md)
puts in the program, in place of the separate unwind metadata the base passed beside it.
`Program.cleanups` holds every plan, each a list of entries and a kind, and `Body.unwind`
names one plan per instruction. Ten new invariant strings use the existing internal
bytecode-invariant error. Each reports the body and the instruction whose plan, resume plan,
return plan or cleanup it concerns, except two: `plan entry zero is the empty scope plan` is
a fact of the program's plan table and reports neither, like the existing
`writeback entry zero is empty`, and `instruction plans align with code` reports the body
alone, like the existing `instruction metadata aligns with code`.

- `instruction plans align with code`: `Body.unwind` has one entry per instruction.
- `an instruction names an existing plan`: every entry indexes the plan table.
- `plan entry zero is the empty scope plan`: entry zero, which every fresh frame starts on,
  has no entries and is a scope plan.
- `a resume plan names an existing plan` and `a resume plan is a scope plan`: a
  pending-call plan resumes with a plan that exists and holds no argument owners of its own.
- `a return plan names an existing plan` and `a return plan is a scope plan`: an `inout`
  writeback's return plan likewise.
- `a structural cleanup names a scope plan`: an `Op::Cleanup` closes a scope plan, never a
  pending-call plan.
- `a call with writebacks names a pending-call plan`: a `Call` that takes owners from `inout`
  places names a pending-call plan, because a scope plan runs no owner the call has taken; an
  owner taken before a later take traps exists only inside the instruction, where no check
  of a plan against the state at an instruction sees it.
- `a plan slot lies within its frame`: every entry of an instruction plan, a resume plan, a
  return plan or a structural cleanup names a register of the body.

These checks cover the table's shape: that each plan exists, has the right kind and names
registers of its frame. They do not decide which owners a plan names. A scope, resume or
return plan that names a register uninitialized at its exit is admitted, and if that exit
runs, the VM stops at its internal assertion `an initialized slot is materialized`; the
[implementation record](wirm-plans-2026-09-22.md#a-retained-place-plan-that-names-a-consumed-temporary)
reproduces this for the compiled return plans that name a consumed temporary. A plan that
omits a live owner is admitted too, and drops that owner without its close call. Both
belong to the move-path dataflow of ADR-0145 section 8.

The [fixtures](../../crates/wizc/src/vm/verify/tests.rs) pair each refusal with valid
bytecode that differs in one plan-table field. That includes an out-of-frame slot in a
structural `Cleanup` plan, which the base reported as `a register lies within its frame`
and which is now `a plan slot lies within its frame`. The earlier initialization, borrow and
place fixtures keep their assertions and refusal positions with their plan indices shifted
by one where a plan was pushed at the reserved entry zero. The `unwinding` argument of the
validator and of the ownership pass is gone: both read the plans from the program. The
initialization analysis keeps its pre-instruction owner check for pending-call plans only,
as before. The evidence that the table equals the base commit's plans at every instruction
and every abnormal exit is in the
[implementation record](wirm-plans-2026-09-22.md).

## Metamorphic relations, 2026-10-02

A metamorphic relation pairs a program with a rewrite of it that means the same thing by
construction and requires each backend to answer the same for both. Backend agreement
holds the tree walker and the VM to each other, so a defect they share passes it; a
relation holds each backend to itself. This slice delivers the five rewrites that
[G-023's acceptance](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
names, as part of the second level of its validation ladder, held over the generated
corpus of [`tests/differential.rs`](../../crates/wizc/tests/differential.rs) by
[`tests/metamorphic.rs`](../../crates/wizc/tests/metamorphic.rs). It is `tested` evidence
on that corpus, with each rewrite's construction `argued` from its code and checked by unit
tests. It does not establish semantic preservation for other programs and does not close
G-023, M1 or the Foundation gate.

### What the generator records

A rewrite reads facts the [generator](../../crates/wizc/tests/support/generated.rs) records
where it writes each piece, instead of parsing the program again. Every name the generator
binds is kept apart from the text around it, at its binding and at every read: the
bindings of `main`, pattern bindings, loop locals, closure and function parameters, and the
names of generated functions. A statement records the bindings of `main` it declares,
whether it prints or calls something that does, and whether it may panic; a `let` of one
name records its value. A piece may panic when it holds `Int` arithmetic, `Float`
arithmetic (the [Float contract](../spec/03-types.md) panics on an infinite or NaN result
and on division by zero), or a call to a function whose body may. No generated form
suspends: the generator writes no `spawn`, `scope`, channel or sleep.

The restructured generator writes byte-identical programs. A reviewer's side-by-side
harness takes the base's generator and the change's from Git objects, builds both into one
standalone Rust program that does not link the compiler, draws each program from both off
the same state, and requires the same text and the same generator state after every draw.
It passed over the 21,932 programs the existing generated tests and the ignored soak draw
(62,441,253 bytes, each program followed by a newline) and over 128,800 further draws:
2,400 per seed from the backend differential's stream, as many as a relation may draw, and
25 from each of 4,000 arbitrary states. The harness and its output are retained with the
review's records in the private records mirror, in
`2026-10-01-round-3/reviews/oracles-review-1-evidence/genid/` (`prep.py`, `main.rs`,
`run-sep.log`), each file listed with its sha256 in that evidence directory's
`MANIFEST.sha256`. The runner the generated tests share (`outcome`, `native_outcome`,
`per_seed`) moved with it from `tests/differential.rs` to the support module, unchanged, so
both test binaries run programs and report seeds one way.

### The five rewrites

The rewrites live in [`metamorphic/transform.rs`](../../crates/wizc/tests/metamorphic/transform.rs).
Each refuses a target whose condition fails rather than producing a program of another
meaning.

| Rewrite | Construction | Refused when |
| --- | --- | --- |
| Rename a bound name | Every recorded occurrence of the name becomes a name the program does not contain anywhere, so each read keeps its binding and nothing can capture one or be captured | The new name occurs in the program |
| Reorder independent items | Two neighbouring generated functions trade places, or two neighbouring statements when the second reads nothing the first declares and at most one of them prints or may panic; no statement writes a binding another declares | Either condition fails |
| Inline a `let` | A `let` of one name, whose value cannot panic, print or suspend and which is read exactly once, is removed and its read replaced by the value in parentheses; the bindings the value reads are the same bindings at the read, because no generated binding shares a name with one of `main` | The value may panic, or the binding is read other than once |
| Extract a function | A run of one to three consecutive statements moves into a new function: the bindings of `main` it reads become parameters of the same names, passed by value, and each binding it declares that a later statement reads is written back through an `inout` parameter into a `var` the caller declares first with the generator's simplest value of its type; the function says `uses io` exactly when the run prints | The run is not consecutive |
| Add a dead branch | `if false` holding a generated `print` over the bindings in scope goes between two statements | A binding the body reads is declared after it |

Unit tests in the same file check each construction on the 720 programs of the backend
differential, without running them. Renaming back restores the original text exactly. An
admitted reorder, inline or extract meets its conditions and a refused one fails one; the
corpus exercises every refusal (394 neighbouring statements refused because the second
reads the first, 2,204 because both print or may panic, 97 lets whose value may panic, 425
read other than once, and a run with a gap in every program of three or more statements).
An admitted inline removes exactly the binding and adds exactly
the parenthesized value. An extract passes exactly the bindings its run reads and writes
back exactly the bindings later statements read. A dead branch begins with `if false` and
leaves every other piece as it was. A further test checks the record itself: no binding of
`main` is declared twice or written before its declaration, and no recorded name longer
than one letter appears in the text around the recorded names. The one-letter names (`n`,
`v`, `x`, `p`, `l`, `t`, `i`) are letters of other words, so that they are always recorded
is `argued` from the generator's code.

### How a relation is held

For each relation and each of the backend differential's 12 seeds, the test draws that
differential's programs in order and rewrites the first 60 the relation fits, choosing
the target from a separate stream: 720 rewritten programs per relation. Renaming fits 720
of the first 723 programs drawn, reordering 720 of 1,298, inlining 720 of 10,319 (at most
1,021 for one seed), and extraction and dead branches every program. A program and its
rewrite must print the same output and panic with the same message on the tree walker and
on the VM, each backend compared with itself. The panic is compared by its message, not
its location, because every rewrite moves code, as the formatting relation already does; a
generated program never calls `exit`, so the same panic, or none, is the same exit status.
The VM with native code runs every program and its rewrite as well, all 720 per relation,
and must agree in output, error output and panic message, before and after. Until
2026-10-22 (`dc7997d7`) that native comparison covered only the first 8 rewritten programs
of each seed, 96 per relation. Each native-enabled run is classified as wholly compiled
code, native regions with the VM running the rest, or the VM alone, and each test fails
when its wholly compiled runs fall below a floor of half the count measured when the floor
was set (45 to 51 per relation).

A disagreement fails the test with the smallest list of pieces on which the rewrite still
applies and still changes an observation, found by the existing shrinker; the rewrite's
target follows the pieces the shrinker keeps. The failure path has its own test,
`a_rewrite_that_changes_meaning_is_reported_on_a_smaller_program`: a branch made live is
caught and reported on a smaller program that still shows the change. The relation tests
are its success path.

### Results

All five relations hold on the tree walker, the VM and the native-enabled VM over 720
rewritten programs each, 60 for each of the 12 seeds (`tested`). Of each relation's 1,440
native-enabled runs, the programs and their rewrites, 91 to 102 run wholly as compiled
code and the rest run native regions with the VM running the rest, so the native
comparison is complete-native evidence only for those runs. Between 2026-10-02 and
2026-10-22 the native comparison covered 96 programs per relation. Rename, reorder, inline
and dead branch held natively from the change; extraction holds natively since 2026-10-04,
after the repair below.

The extract relation did not hold natively at first. At seed 55, case 4, the rewritten
program printed a different tree natively than on the VM. Reduced by hand to the
differential prelude and `fn id(n: Int) -> Int { n }`, the statement
`print("{id(match Some(7) { Some(q) => 3, _ => 0 })}")` printed `3` on the VM and `0`
natively, in `main` or in a function it calls; with the call's result returned instead of
interpolated, or with an `if` in place of the match, the two agreed. The native
differential's 96 programs never held this shape; moving the statement into a function
changed what native code it reached. The cause was in the native tier, which took a
register-wide scalar type the bytecode compiler records for a copy as a proof of what the
copy holds. The runtime-tcb lane's `0a45727` repairs it, and it is on `main` from
`6ced523`; the
[native correctness record](native-correctness-2026-09-26.md#a-match-passed-as-a-call-argument-2026-10-03)
states the cause, the repair and its fixtures. With the repair, the extract relation's
native comparison held over the same 96 programs as the other four, seed 55's among them,
and since `dc7997d7` `extracting_a_run_of_statements_into_a_function_changes_nothing` holds
it over all 720 (`tested`).

While the relations were written, the inline relation caught one unsound fact of the
generator's own: `Float` arithmetic was recorded as unable to panic, so a `let` whose
value divided a `Float` by zero was inlined past a `print`, and the panic moved after the
output (seed 1, case 125). The fact now follows the Float contract, and the generated text
did not change.

### Negative controls

Each relation has an isolated negative control, run on 2026-10-03 at `a720376`. In a fresh
copy of that commit, one rewrite was made deliberately wrong, and the relation's unchanged
test caught it on generated programs, reporting each catch on a shrunk program; an
unchanged copy of the same commit passed first. No production code changed in any control:
the wrong code is the test's own rewrite.

| Wrong rewrite | Seeds caught | What the shrunk reports show |
| --- | --- | --- |
| A rename that captures: the new name is a binding of the same type inside a piece that reads the renamed one | 5 of 12 | Four programs that still check and change their output, a read now meeting the inner binding; one that no longer checks |
| A reorder across a dependency: any two neighbouring statements trade places | 12 of 12 | A statement moved before the binding it reads, two prints in the other order, or a panic moved across a print |
| An inline past an effect: a `let` whose value may panic is inlined | 8 of 12 | A panic that now follows output, or vanishes because the run never evaluates the inlined read |
| An extract that drops a writeback: the first binding it should write back is not | 11 of 12 | A binding that keeps the placeholder its `var` was declared with, so the output changes |
| A branch that is not dead: `if true` in place of `if false` | 12 of 12 | An extra printed line, or a panic while evaluating it |

This is `tested` evidence that each relation fails on a wrong rewrite of its class over its
own corpus; it does not measure what share of a class's mistakes the relations would
catch. The procedure, an extract of every run, and a manifest with each wrong rewrite as a
diff and each test executable's sha256 are in the
[controls' artifacts](artifacts/metamorphic-2026-10-02/README.md). The full logs are
retained with the round's task records in the private records mirror, in
`2026-10-03-round-4/evidence-oracles/stage-2/`, each listed with its sha256 in
`evidence-oracles/MANIFEST.sha256`.

### Limits

The relations cover the generator's shapes and the five rewrites applied one at a time,
never composed. A rewrite's meaning preservation rests on the recorded facts, whose
soundness is `argued` from the generator and tested only as far as the relations
themselves would expose it. Panic locations, the frames a panic prints, allocation and
reference-count observations and scheduler behavior are not compared. Native execution is
compared on all 720 programs per relation, most of them as regional runs. The generated programs hold no resources, no loops
with `break` or `continue` and no suspension, so the relations say nothing about cleanup
order, abnormal unwind or scheduling.

## Loops and calls in the Core reference, 2026-10-03

The [Core reference](../../crates/wizc/tests/core_reference/mod.rs) now admits a bounded
loop form and direct calls between generated functions, beside its Boolean control, call
phases and scalar locals. [`calls.rs`](../../crates/wizc/tests/core_reference/calls.rs)
holds a small-step machine whose every step is one transition of the
[Core relation](../formal/core.md): `[R-CONTEXT]` order for operands and arguments,
`[R-CALL]` for entry, return and `inout` writeback, and `[R-CONTROL]` for branches and
loops, whose `for` and `while` forms and their pass, `break` and `continue` transitions
live in [`loops.rs`](../../crates/wizc/tests/core_reference/loops.rs). The machine holds
integers, Booleans and names, and imports nothing but the standard library, so it shares
no type, checker, lowering or runtime value with the compiler. This is finite conformance
evidence, `tested` on the programs below; it is not a proof, and the
[propositions](../formal/core.md#8-stated-properties) these rules serve, T1, T3 and T7,
stay `specified`.

### The programs

A seeded generator in `calls.rs` writes 96 programs, one per seed. Function `f0(event,
value)` prints `e:event` and returns `value`; it is an ordinary generated function and a
call of it an ordinary call, so when each operand is evaluated is part of what a program
prints. Each program then declares two to four functions over `Int`, each calling only
functions declared before it, so every program ends. A function prints its first argument
through `f0`, accumulates into a `var`, and holds one loop: a `for` over a range whose start
and end are read through `f0`, so evaluating them once shows, or a `while` counting down
from at most 3 whose test reads through `f0`, so every evaluation of the test shows. Each
pass adds the counter, sometimes leaves under a test of the counter with `break`,
`continue` or `return`, and sometimes calls an earlier function with value arguments read
through `f0` and the accumulator as an `inout` argument. A function with an `inout`
parameter adds its accumulator to it last. `main` calls two functions, the last declared
first, and prints each result and the variable each wrote back.

The [harness](../../crates/wizc/tests/core_oracle.rs) computes each program's expected
output with the machine before invoking the compiler, renders the program from the same
description as Wizzy source, requires it to check with no diagnostic at all, and runs it on
the tree walker, on the VM and on the VM with native regions. Each backend's output is
compared with the expectation separately. A program written by hand pins the machine
itself: its expected output and transitions were calculated by hand and are written in the
test.

The 96 programs reach every transition the subset names: 1,698 calls, 137 `inout`
writebacks, 381 loop passes, 72 loops that run no pass, 29 `break`s, 33 `continue`s, 45
`return`s from inside a loop, and calls four deep. The population test requires at least
half of each count, and calls four deep, so it fails if the generator stops reaching one.

### Result and subset

All 96 programs match the expectation on the tree walker and on the VM (`tested`,
Windows GNU debug build at the change). They also match it on the VM with native
regions, but native code covers only parts of them. 53 of the 287 generated functions
other than `f0`, in 46 of the 96 programs, hold a region native code can enter, a static
count of the compiled programs; no generated function compiles to native code whole,
because each calls `f0`, which prints. The runs themselves start a native region 67 times,
in 32 of the programs; in the other 64 no native code runs. The native test fails if fewer
than half of the 53, of the 67 or of the 32 remain (`tested`).

The admitted subset is: `Int` and `Bool` values; `let`, `var`, `=` and `+=` on `Int`
locals; `+`, `-`, `<` and `==`; `if` (the machine also takes an `else`, which no program
writes); `for` over an exclusive `Int` range whose start and end are evaluated once, in that
order; `while` with its test before every pass; `break`, `continue`, and `return` from
inside a loop; direct calls of functions declared earlier, with `Int` parameters passed by
value or `inout`, value arguments evaluated left to right, and an `inout` place taken once
the values are ready and written back on return, an early return included; and `print` of
an `Int`. Each function has at most one `inout` parameter, so the order in which several
places are taken and written back is the machine's rule, and no program checks it.

Outside it remain recursion and the call-depth budget, closures, captures and function
values, aggregates, lists, strings beyond a print's label, `match`, `loop` without a test,
`for` over a list and mutating iteration, labeled control, panics with abnormal exit and
cleanup, resources, tasks and suspension, and arithmetic overflow, which the generator's
bounds exclude. Every name is unique within its function, so shadowing is not exercised,
and the generator never passes one place twice to a call, which the checker's exclusivity
rule would refuse.

### Sensitivity to a wrong shared lowering

The tree walker and the VM share one lowering, so a defect there passes backend agreement;
the reference is meant to catch it. In a fresh copy of `94091dd`, the lowering of a range
(`N::RangeExpr` in `crates/wizc/src/lower/finish.rs`) was changed to take a range's first
operand as its end and its second as its start; an unchanged copy of the same commit
passed first. With the change, the test failed on its first program, seed 0: in
`for i4 in f0(14, 0)..f0(15, 2)`, both backends printed `e:15` before `e:14` and ran no
pass, so the tree walker and the VM printed the same output as each other, and the
reference's expectation rejected both. This is one experiment showing that the reference
can reject a defect the backends share; it does not measure what share of lowering
defects the reference catches. The logs, both test executables' sha256 and the change as a
diff are retained with the round's task records in the private records mirror, in
`2026-10-03-round-4/evidence-oracles/stage-3/`, each listed with its sha256 in
`evidence-oracles/MANIFEST.sha256`.

## Test cost of the relations and the widened Core reference, 2026-10-03

This slice adds one test binary, `metamorphic`, and changes two: `differential`, whose
runner moved to the shared support module, and `core_oracle`, which gained the
loop-and-call tests. Each side was built from its own `git archive` copy, the base
`ff3358c` and the head `e6a2b7f`, in a Windows GNU debug build. Each executable then ran
alone inside a build slot, base before head, binary by binary, in two rounds. The times are
each executable's own wall clock, without the wait for a slot (measured).

| Binary | Base, rounds 1 and 2 | Head, rounds 1 and 2 | Tests, base and head |
| --- | --- | --- | --- |
| `differential` | 62.1 s, 52.4 s | 61.9 s, 52.9 s | 9 passed and 2 ignored on both |
| `core_oracle` | 16.0 s, 14.3 s | 16.5 s, 15.0 s | 3 passed; 7 passed |
| `metamorphic` | absent | 164.2 s, 166.7 s | 21 passed |

The host was not quiet. Before and after every run, one or both of the other two build
slots held other work: a reviewer's full commit tier throughout, and other lanes' test
runs and checks. `differential` is the same code on both sides, so its ten-second drop
between rounds is that load changing. Within a round, base and head ran under the same load
and differ by under a second for `differential` and `core_oracle`. On this measurement the
slice adds about 165 s of test time per run of these binaries, nearly all of it the
metamorphic relations; the moved runner costs nothing measurable, and the four new Core
tests about half a second. The logs, the executables' sha256, the other slots' holders
around each run and the harness are retained with the round's task records in the private
records mirror, in `2026-10-03-round-4/evidence-oracles/stage-4/`, each listed with its
sha256 in `evidence-oracles/MANIFEST.sha256`.


## 2026-10-07: declaration boundary controls

The G023 step-2 candidate starts from `fb0b88ce786eef913ebc4f3632a9373f9614c7bc`.
Its declaration controls mutate capture arity/storage and the direct-callee inout set,
and check a body with no callers still rejects an uninitialized inout return. REPL
controls cover item publication, incompatible retained capture arity, the last successful
registry surviving a runtime panic, and exact/one-under work and storage preparation
with cancellation. The builtin delivery control distinguishes the declared return plan
from an empty scope by the held resource's close trace; the successful execution is
checked alongside it. The integrated builtin-mode control admits canonical `ListPush`
and `Print` declarations, refuses each with its mode flipped, and admits it after
restoration; unused declarations are checked too. These controls establish the
declaration boundary only. They
do not establish the move-path validator, source-move corpus agreement, or portable
byte roundtrip required by the later G023 checkpoints.


## 2026-10-07: operand representation controls

G023 step 3 starts at `2ed75b275cb8e7344e740628ac27cea442326488`. Its structural
controls pair representable operands with rejected borrowed assignment, construction,
projection, path read, iteration and path-write sources; capture roots in local-only
families; nonempty load bases; and projected root-store targets. Refusals retain the
instruction position. A separate finalization control starts with a nonempty path
zero and duplicate later empty entries, checks every legacy projection reference and
writeback shifts once, and checks aligned metadata and all original pool entries
survive. Snapshot controls reject borrow mode and nonempty source paths beside a
valid checked closure. The memory oracle keeps its independent reference execution;
only its input instructions and path-pool finalization change at this checkpoint.
These controls establish representation domains, not the independent move-path
cleanup validator required by step 5.

The source-bound step-3 candidate subsequently passed the complete corpus and
paired runtime comparisons. The [WIR-M measurement record](wirm-plans-2026-09-22.md#2026-10-07-step-3-corpus-and-paired-measurements)
owns the candidate revision, corpus counts, normalization boundary, timing and
sampled-state limits, runtime observations and receipt hashes. These are `tested`
representation comparisons against step 2. They do not establish the later
source-move correction or independent ownership validator.

## 2026-10-07: tuple assignment delivery plans

The canonical linearity walk now records each tuple destination's cleanup state
before delivering its value. A successful delivery restores that destination and
marks the corresponding right-hand-side field as moved. A later target therefore
sees the restored prefix and the remaining right-hand-side fields; it never sees
a destination that has not yet been filled. Successful completion has an explicit
structural cleanup entry for the right-hand-side container and its moved paths.
These producer facts and their tree-walker consumption are `implemented` and
`tested`. The independent WIR-M disposition validator remains a separate G023 stage.

The nested `(first, (values[4], second))` control checks the exact pre-delivery
owner set and nested moved paths. Its tree-walker pairs cover success, an invalid
index, a panic in target evaluation, a typed guest-call-depth limit and an early
return. Each closes the remaining right-hand-side resource and the already
restored destination once, preserving the cleanup trace. The compiler's new
source-path owners are exercised at every admission and poll with error,
cancellation and panic, beside exact and one-under work/storage runs. These
controls replace neither the full source corpus comparison nor the backend cost
measurements required by ADR-0145.


## 2026-10-07: consuming list-slice residue

Consuming a slice of a linear list now transfers only the selected elements. The
canonical producer keeps the whole base temporary in the slice operation's unwind
plan, then records its residue in the existing cleanup plan before owning the result.
The tree walker replaces selected elements with empty values in that temporary,
preserving its acquisition position. Existing expression cleanup closes the unselected
residue in reverse source order. Copy-list slicing preserves its input.

The source control selecting `[1..2]` from resources numbered 1, 2 and 3 prints
`closed 3`, `closed 1`, then `closed 2`. Empty and full selections also close every
resource once. Bounds failure, index panic and a typed guest-call-depth failure retain
and close the complete base as 3, 2, 1. Observable base and index functions execute
once in written order. These canonical producer facts and tree-walker traces are
`implemented` and `tested`; the separate WIRM consumer needs its own integration
controls.

If residue cleanup fails, its continuation still owns the remaining residue and the
pending selected result. On the first failure, the existing caller-plan override
excludes exactly the drops owned by that continuation. The first close failure stays
primary; remaining residue and selected-result failures are suppressed in cleanup
order. A paired bounds failure stays primary before all three close failures. An
outer resource still closes afterward. Successful nested cleanup leaves a later
caller panic's cleanup plan current.

Exact and one-under work/storage limits plus ordinary failure, cancellation and panic
at every compiler admission and poll cover the changed producer boundary. A shifted
source edit retains actual unchanged inference and linearity result owners while
rebinding the slice's complete-base unwind and residue cleanup facts. Complete tables,
diagnostics and effect summaries equal fresh checking. These focused controls do not
replace the final combined backend and cost gates.


## 2026-10-07: exact mutating-loop vacancies in the tree walker

The tree walker removes the exact transferred element position before abnormal
cleanup can expose the remaining collection to a nominal resource's `close`.
The captured collection place and current turn index identify that vacancy;
legitimate `()` values are never searched for or removed by value. This follows
[ADR-0106](../decisions/0106-mutating-iteration-is-an-exclusive-element-projection.md):
abnormal exits do not write the binder back, and the collection owns every
remaining element.

Place writes and takes use the same mutable traversal. Vacancy removal resolves
the captured projection through the shared Value storage operation; slice windows
carry offsets without constructing an owning temporary list. The exact selected
slot must contain the transferred hole; an invalid claim fails without removing a
present value. The shared list removal operation preserves unique sliced backing
storage and detaches a genuinely shared snapshot. Iteration reads its
initial length through the existing borrowed place projection, so startup does
not create an artificial COW alias.

Real-source controls close `Row(xs: [1, 2])` with `[2]` after a first-turn panic
or guest-call-depth refusal. Fallthrough and `continue` retain `[11, 12]`, while
`break`, explicit return and a propagating `try` retain `[11, 2]`. A list of real
Unit elements retains both unvisited Units after a first-turn panic. A nested
collection index prints once. Taken resource cleanup precedes the reverse-order
unvisited elements, and close failures remain suppressed beneath the original
loop panic.

Private controls separately exercise direct, cell and captured-cell roots and
composed slice windows, preserving the unique backing allocation after both a valid
removal and an invalid claim. Combined source
controls also exercise slice collections and composed windows: removing the first
taken element of `[9, 1, 2, 8][0..4][1..3]` leaves `[9, 2, 8]` in the resource.
These walker controls do not establish a VM, native or compiler-scale gate.

The combined source control exposed a determinism-checker refusal before execution:
assignment-place resolution did not accept a list slice. That resolver now maps a
slice update to an imprecise element path at the same collection depth. Whole-slice
replacement projects its elements once; nested windows widen the existing element
selector. Existing conservative replacement retains unselected channel owners.
Source controls accept composed mutating slices and still reject two task owners
using a channel introduced through a slice. Exact and one-under work/storage limits,
plus ordinary failure, cancellation and panic at every admission and poll, preserve
the previous environment until the complete replacement is published.

## 2026-10-07: explicit consuming-cursor exhaustion cleanup

The canonical linearity producer now records the consuming loop's cursor in the
loop statement's normal cleanup plan. Exhaustion leaves an aggregate of moved
elements; that residue still needs explicit disposition under ADR-0145. The old
producer marked the cursor moved before closing its scope, omitting that plan.
Existing `break`, return and abnormal-exit plans already own their cursor cleanup.
The normal cleanup's failure continuation excludes the cursor it is disposing.

The tree walker selects this normal plan on exhaustion, including an empty
iterable. A `break` keeps its existing cleanup and bypasses the exhaustion path.
Source controls inspect the still-live frame after empty and complete iteration,
`continue`, `break`, return and panic: the cursor slot is uninitialized, and each
resource closes once in the existing order. Canonical-plan controls separately
retain an outer owner and verify disjoint cleanup and failure-continuation sets.
Exact and one-under work/storage limits plus ordinary failure, cancellation and
panic at every producer admission and poll leave the input tables unchanged.
These producer and walker properties are `implemented` and `tested`; the WIRM
consumer and final backend cost gate remain separate integration evidence.

The fixed determinism fixture acquires one additional normal cleanup fact: the
prelude's generic `map` cursor, with type `List<T>` and no constant moved paths.
The scan now follows that cleanup type and retires its traversal owners. Its bill
changes from 56,099 / 659,100 to 56,236 / 660,772 work / storage; workspace retirement
changes from 10,730 / 8,256 to 10,747 / 8,640. The other five phase bills are unchanged.
A control removes only that cursor fact from copied fixture tables and recovers
every previous phase bill. The integrated total is now 68,762 / 695,556 with one
diagnostic, and exact and one-under limits retain their original refusal semantics.

## 2026-10-07: retained selected types for `inout` arguments

Each canonical `InoutSource` now retains the resolved type of the selected source
place beside its parameter index and copy-or-move mode. Finalization already
resolved that type to decide the mode; it now keeps the same value. A field's
selected type can differ from its containing owner's type, and a generic formal
parameter can be more conservative than the actual argument. Neither is a
substitute for this source fact when WIRM classifies argument seating.

The type participates in controlled copying, retirement and immutable-result
rebinding. Place-only arguments still create no expression-type or linear
temporary entries. Source controls retain exact types for named and method calls,
generic and nested-closure bounds, late-inferred lists, list and map elements,
and resource collections. Scalar and nested owned-type controls exercise exact
and one-under limits plus ordinary failure, cancellation and panic at every
transaction charge, admission and poll. A shifted declaration-ID edit preserves
the unchanged inference owner while rebinding its selected nominal type; all
tables, diagnostics and effects equal fresh checking. These canonical facts are
`implemented` and `tested`; the WIRM seating-class consumer needs its own coupled
validation.

## 2026-10-09: qualified source-move migration costs

ADR-0145 migration step 4 is qualified at `85b0db6d`. The retained packet covers
1,505 classified corpus entries, 868 successful compilations, 59 unchanged portable
v1 byte identities with explicit decode/re-encode comparisons, and 28 successful
runtime variants. The clean source passes the nine-command integration gate.
Earlier failed migration gates remain retained. These results are `tested` stage-4
evidence; they do not qualify the independent stage-5 validator or compiler scale.

The paired cost observations use Rust's default dev build profile, distinct from
Wizzy's compiler-operation budget profile. The observer does not change the driver's
compiler requests. They cover 1,201 primary entry identities and 1,241 compiler
invocations. Static totals below cover their
714 compiled entries, rather than all 868 successful corpus compilations. Timer-only
wall observations include observer overhead and visible editor/background activity;
coordinated quiet excludes task builds, not all host work. These are not release
latencies or Tier A measurements.

| Source | Bodies | Instructions | Interned cleanup plans | Lowering total (s) | Ownership-pass total (s) | Validation before (s) | Validation after (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Step 2 | 6,124 | 178,886 | 11,035 | 1.6017188 | 2.5937387 | 0.3155937 | 0.3270212 |
| Step 3 | 6,124 | 178,886 | 11,035 | 1.3473636 | 2.2808679 | 0.2567572 | 0.2515329 |
| Stage 4 `85b0db6d` | 6,124 | 183,416 | 23,425 | 4.4311220 | 6.1292904 | 0.5483161 | 0.5548071 |

The separate all-corpus static inventory covers all 1,505 classified outcomes.
Both qualified baselines and stage 4 compile 868 programs containing 7,572 bodies.
Instructions grow from 211,975 to 217,345, interned cleanup plans from 13,768 to
29,194, and cleanup-drop entries from 21,976 to 48,351. These are complete static
program totals, not runtime dispatches or the 714-entry paired timing subset.
The inventory is `corpus-baseline/stage4-owner-final-static-inventory-20261009.json`
(SHA-256 `ee84c57324ae977a8be521bff1c530c8b2ef11e2271a3d7263859a013a68888a`).

The separate sampled-state observer records simultaneous payload estimates, not
allocator use, resident memory or total process peaks. Its initialization snapshots
count bitset, map and set payloads at the boundaries before and after instruction
transfer and after successor merge. They exclude allocator and BTree-node overhead,
unused BTree capacity, program input pools, uncounted stack frames, and
intra-transfer/merge temporaries. Empty bodies return before dataflow allocation;
they and global-only empty programs have no state samples, so these estimates do
not measure their global-only storage. Before optimization, the baseline
payload winner has 71 states, 461 containers, 428 cells and 15,358 payload bytes;
stage 4 has the same states/containers, 430 cells and 15,366 bytes. After optimization,
the baseline winner has 101 states, 641 containers, 607 cells and 20,668 bytes; stage
4 has 609 cells and 20,676 bytes. The baseline reports 10,853 observations per
validation phase and stage 4 reports 21,706: identical invocation, entry, body and
phase keys recur through an additional summary fixed-point pass, not twice as many
static bodies.

The new producer observer has no synthetic historical zero. Its payload-winning
snapshot has 8 states, 1,036 containers, 3,071 cells and 114,832 bytes; its distinct
cell-winning snapshot has 4 states, 1,030 containers, 3,073 cells and 114,712 bytes.
Independent maxima are not summed, and sample-mode timers are excluded from the
paired timing table.

The seven retained workloads record these plain-VM instruction counts:

| Workload | Step 2 | Step 3 | Stage 4 |
| --- | ---: | ---: | ---: |
| alloc_churn | 15,557,016 | 15,557,016 | 15,761,816 |
| cow_shared | 201,411 | 201,411 | 211,411 |
| cow_unique | 16,032,794 | 16,032,794 | 17,032,794 |
| deep_drop | 12,900,051 | 12,900,051 | 12,900,050 |
| frame_reuse | 21,000,016 | 21,000,016 | 21,000,015 |
| green_fanout | 2,500,030 | 2,500,030 | 2,500,030 |
| list_map_churn | 4,899,016 | 4,899,016 | 4,902,016 |

No retained workload increases its retain, copy-on-write clone or allocation count
against either qualified baseline, and native-enabled and plain-VM memory counters
agree. Instruction and plan growth and higher observed compilation/validation
costs remain migration costs, not waived equality requirements. The independent
stage-5 ownership validator has not yet been measured in this packet.

The retained external summary is
`corpus-baseline/stage4-owner-final-metrics-summary-20261009.json`
(SHA-256 `930ebbede4f62002c5465f98b0815df71cdbf913c7a318b863794fb43eb4805e`);
its source-file digests, binaries, profiles, paired receipts and winning raw snapshots
bind each observation. The runtime comparison is
`corpus-baseline/instrumented-stage4-owner-final-20261009-runtime-comparison.json`
(SHA-256 `b5ccf3e6ac2dc5241117cf2c5cdd9444c1254ca94166d0a6f63de99d4e915c67`).
The owner qualification record is `stage4-owner-final-qualification-20261009.json`.
[The WIR-M record](wirm-plans-2026-09-22.md) owns the migration mechanism and disposition.

## 2026-10-09: corrected stage-5 corpus and measured costs

The independent ownership validator and its coupled corrections are `implemented`
and `tested` at `bfb8a059`. The unchanged original corpus completes all 1,505
classified contexts with 867 compilations. All 59 portable-v1 artifacts preserve
their original bytes and pass explicit decode/re-encode checks. The seven memory
workloads complete all 28 variants without a retain, COW or allocation increase
against either qualified baseline. Their outcomes, counters, instruction counts and
native-transition fields match stage 4 exactly; only the independently verified
source path differs. Integration acceptance is recorded separately at the documented
revision; these finite measurements do not claim general semantic preservation.

Four raw diagnostic differences remain in both the original and actual stage-4
comparisons. One original resource-capturing program changes from compiled to
`resource-captured` refusal under the existing resource law. Its already-refused
module group keeps the three original naming errors in order alongside the new
capture error. Two existing refused capture cases keep their messages and fix-its;
attribution moves from the captured name to closure or spawn creation. Original
inputs and failed comparator reports are preserved. The byte-identical negative and
lawful named-`inout` counterpart remain a separate supplement, not replacements for
original corpus identities.

### Paired compiler costs

The primary measurement manifest retains 1,201 entry identities. The paired table
uses the 713 compiled identities common to each historical baseline and the final
compiler, with 1,239 compiler invocations paired by entry and local ordinal. The
lawfully refused original capture source had two baseline invocations and no final
compiled invocation; it is unpaired, not a zero cost or inferred improvement. The
historical stage-4 table above retains its original 714-entry scope.

| Source, paired 713 entries | Bodies | Instructions | Interned cleanup plans | Lowering total (s) | Ownership-pass total (s) | Validation before (s) | Validation after (s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Step 2 | 6,113 | 178,639 | 11,017 | 1.5992264 | 2.5919664 | 0.3149381 | 0.3265529 |
| Step 3 | 6,113 | 178,639 | 11,017 | 1.3455824 | 2.2795401 | 0.2562940 | 0.2511079 |
| Stage 5 `bfb8a059` | 6,113 | 183,160 | 23,391 | 3.8858482 | 5.3515900 | 5.0400009 | 5.4952126 |

These are timer-only wall observations with the default Rust dev build profile,
distinct from Wizzy's compiler-operation budget. Probe overhead includes dictionary
pool reporting. No team build ran concurrently, but the post-sample host observation
found unrelated cargo processes 8556/40560 and rustc processes 21828/38172. Their
overlap was not sampled: no idle-host or uncontended timing claim is made. Sample-mode
times are excluded. These values are neither release latencies nor compiler Tier A
measurements. Higher validation time and instruction/plan growth are reported costs,
not exceptions to the portable-byte or runtime-counter gates.

The complete static inventory separately covers all 1,505 classified contexts:
867 programs, 7,561 bodies, 217,089 instructions and 29,154 interned cleanup plans.
Their dictionary pools contain 96 declarations, 161 parameter entries and 96 call
references. The dynamic pool-capacity winner is primary entry 526,
`an_interface_bound_dispatches_on_every_backend-01.wzi`, invocation 444: 33
declarations and 44 parameter entries occupy 2,136 vector-capacity payload bytes,
with a separate 24-byte outer vector shell. This is retained declaration sizing,
not process memory; historical absence is unavailable, not a synthetic zero.

### Sampled ownership state

The observers report separate simultaneous payload estimates. Initialization's
winning entry is `a_tombstoned_container_keeps_its_order-01.wzi`, index 1,017,
invocation 939: 15,366 bytes before optimization and 20,676 bytes after. They retain
the historical bitset/map/set accounting and its exclusions for allocator and
BTree-node overhead, unused BTree capacity, program pools, uncounted stack state and
intra-transfer temporaries. Empty/global-only bodies have no dataflow samples.

The producer's winning entry is
`deep_direct_recursion_with_large_frames_matches_the_vm-01.wzi`, index 626,
invocation 628. Its payload snapshot has 8 states, 1,036 containers, 3,071 cells and
114,832 bytes. Its separate cell winner has 4 states, 1,030 containers, 3,073 cells
and 114,712 bytes. Incoming block states, working and transfer copies, ordered owner
buffers and sampled cleanup vectors are included; map/allocator overhead and
unsampled transient overlap remain excluded.

The independent validator's payload winner is the same entry and invocation,
body 0, pc 4,014 at `parameter-seated`. Before and after optimization, validator
ordinals 1,255 and 1,256 each report 232,305 bytes, 5 states and 5,375 slots, including
16,125 cell/occupied storage flags. The independent slot-winning snapshots each
have 5,375 slots and 232,265 bytes. The observer counts incoming, working, seated
and final states, CFG/queue buffers, holes, vacancies and sampled claim temporaries.
Map/node/allocator overhead, program inputs, observer bookkeeping and unsampled
intra-operation overlap remain excluded. Per-block storage avoids an instruction
matrix but can approach it when each instruction occupies its own block.

These are sampled payload estimates, not allocator peaks, RSS or total compiler
memory. Winning raw snapshots and identities remain in the summary. Independent
maxima are not summed, and the new producer and ownership families have no invented
historical zero.

The source-bound summary is
`corpus-baseline/stage5-corrected-final-bfb8-metrics-summary-20261009.json`
(SHA-256 `9a602ebe0788f249bc1b2a27236d6c9be49e10ee8e007a4848df1414f858915c`).
The all-corpus inventory is `stage5-corrected-final-bfb8-all1505-static-costs-20261009.json`
(SHA-256 `b419697d9dfd4bb04477a67de85c180aecd12a6c8139df933513f1aa86d6a832`).
The exact stage-4 runtime comparison is
`stage5-corrected-final-bfb8-runtime-vs-stage4-20261009-v2.json`
(SHA-256 `6b036f15d8f143a7604f140cacc6280dc4131b22f4d48af333d8f4a2495d01da`).
The original baseline comparison retains SHA-256
`2c775bf963a88b5d2687e27a5d537ddfadd91cee094425100335c50cef393239`.
Corpus review, explicit codec identities and host observation are retained as
`stage5-requalified-bfb8-corpus-cap-review-20261009.json`,
`stage5-requalified-bfb8a059-codec-20261009/receipt.json` and
`stage5-corrected-final-bfb8-cost-host-observation-20261009.json`.
[The WIR-M record](wirm-plans-2026-09-22.md#2026-10-09-corrected-stage-5-evidence)
owns the mechanism and source-law disposition. Wider Core and native semantic
preservation work remains within the open G-023 roadmap scope.

## 2026-10-09 compiler failure origins

Source compilation now supplies an optional failure catalogue on each bytecode body,
before ownership optimization. Dense body-local site identifiers bind explicit source
origins or a host-entry anchor to entry and instruction probes. The eight kinds cover
try propagation, assertion, panic, host error, cleanup, cancellation, guest-depth
refusal and child-task failure. Try and assertion decisions share their identifiers
with the instruction that completes propagation or raises the assertion failure.

Ownership insertion preserves original probes and gives inserted Releases and edge
Jumps only their continuation's cleanup and scheduler boundary probes. It neither
copies outcome decisions nor allocates duplicate declarations. Validation checks
alignment, references, legal phases and boundaries, required capabilities, declaration
use and paired semantic decisions and signals. Existing bytecode, initialization,
ownership and borrow checks still run before these checks.

Host error names an actual fallible driver operation: stdout, stderr, line input,
text read, text write or directory listing. The guest's Result, Option or panic
mapping does not change that meaning. Synthetic default evaluation has no guest-depth
probe. Constructed and portable programs can lack origins; their ordinary execution
remains available, while coverage must explicitly refuse that absence.

`cargo test -p wizc --lib --locked vm::verify::failure_tests` passed four controls using
the unchanged `examples/v0.2/resources.wzi`: all eight catalogue kinds, shared semantic
identities through insertion, entry anchors and seven metadata corruptions. These are
producer validation controls. They do not establish runtime coverage, the remaining
G-023 ladder, new sanitizer evidence or a held roadmap row.

## 2026-10-09 source and arena boundaries

Debug builds inspect lexer output, the parser's completed lossless tree and the
lowerer's completed arena before returning them, `implemented`. Token inspection
requires contiguous UTF-8 source ranges and a final empty EOF token. An iterative
tree walk requires every token exactly once, every node reachable through one
parent, valid source ranges and the significant-token hull at each node. Arena
inspection uses the existing exhaustive child traversal without allocating child
lists. It checks older-child expression, pattern and type references, item roots,
auxiliary references, source ranges and the closure indexes' bijection. Recovery
nodes remain admitted. These structural checks do not establish literal meaning or
semantic preservation; the independent references remain separate evidence.

The checks consume the existing compiler work, storage and cancellation controls.
Release builds omit these inspections and keep their prior bills. Debug empty-source
exclusive bills are lexer work 3/storage 160, parser work 17/storage 1056 and lowering
work 3/storage 128. The lexer adds one visit per token. The empty tree adds five
visits (entry, node, token, pop, reachability) and 256 storage bytes (three 64-byte
records and two four-slot vectors). Empty arena inspection adds one visit and no
storage. Exact and one-under owner tests preserve refusal assertions, `tested`.

The owning modules pass 78 syntax tests, 34 lowering tests and five arena controls,
including all 17 v0.1/v0.2 example sources and the prelude. Corrupt source ranges,
indices, cycles, duplicate tokens, item roots and closure mappings are refused.
Cancellation returns a typed stop; deliberately asserted corrupt unpublished results
panic without returning a value, after which valid source still lowers. These bounded
controls do not inject a fault into a published database memo.

Database consumer bills still need their separately owned update at the shared
integration base. The empty parse DAG changes from work 26/storage 1088 to work
32/storage 1344; the empty lower DAG changes from work 34/storage 1280 to work
41/storage 1536. The three exact database assertions exposed those changes and remain
pending, with their original release formulas preserved. This source stage does not
complete G-023 or declare a held row.

## 2026-10-09 WIR and native pass inspections

Bytecode validation now derives pointwise primitive representations from intrinsic
instructions, flat copies and reachable control flow, `implemented`. Sparse block
states retain conflicting known representations at joins. Typed primitive operands,
direct-call parameters, returns and scalar annotations must agree with those facts.
Unknown projected, dynamic and producer-classified values remain a trusted boundary:
this inspection is not an independent source typechecker or a translation proof.
Existing initialization, ownership, borrow and failure-origin checks remain active.

Debug ownership rewrites check that only permitted copy-to-move or copy-to-borrow
changes occur and retain writeback parameter, destination and delivery facts.
Insertion compares original instructions and aligned facts, normalizes branch targets
through one continuation map, and requires inserted Releases and Jumps to use their
actual continuation's unwind plans and boundary probes. Float literals compare their
bits, including signed zero and NaN payloads. These relational checks preserve the
rewrite skeleton; existing independent initialization, ownership and borrow analyses
still decide whether the resulting transfers and cleanup claims are legal.

Debug native preparation permits only scalar claims present in the input body.
The shared native dataflow solver checks that a join's reported change equals its
actual state change, then independently checks leader and reachable-entry shape.
These checks do not replay every native transfer or prove native translation.
They add debug inspection work and state; release builds omit them.

Writing controls pass the original four representation cases, all 163 validator tests, four
relational-memory controls, 19 memory tests, four independent memory-oracle controls,
three native invariant controls, 11 native dataflow tests and four preparation tests,
`tested`. The existing backward-edge initialization positive fixture now overwrites
its Boolean loop condition with Bool rather than Unit. Its initialization experiment,
Release mutation and refusal-at-PC-0 assertions remain unchanged.

The first touched tier passed 429 of 430 selected tests; the native unchecked-access
guard control exposed a new inspection error in unchanged `examples/v0.1/inout.wzi`.
At main's call PC 24, the first argument window still holds an earlier String.
The VM seats its Int inout parameter from the declared Local(1) writeback place
immediately before dispatch. Pointwise validation now inspects that actual taken place,
which independently carries Int(90), and ordinary arguments still inspect their
window values. The exact example validates before and after optimization and the
unchanged native guard control passes. A separate control admits stale and uninitialized
inout windows and refuses a known Float taken place at the call. Seating is sequential:
a sparse temporary state applies every ordered writeback before checking the final
argument window. An earlier seating can overwrite a later source; this remains visible
even when the earlier parameter has no scalar annotation. The admitted overlap control
uses a declared cell; an ordinary consumed window slot is already refused by existing
initializedness. Disjoint windows and lawful cell overlap pass beside wrong-dispatch
typing and ordinary-argument refusals, with six focused representation controls and
12 seating cases, `tested`. No fact is
replaced with Unknown to admit the source call.

Three failure-origin controls pin scalar-only fast-path admission and linear facts
from parameters, captures, calls, defaults, projections and literals. Nonempty cleanup
entries, vacancy-only plans, map cleanup and writeback return plans remain declared
even when the body has no linear producer fact. These are capability checks, not
runtime coverage. The widened Core references, finite native translation domain and
isolated wrong transformations remain separate completion requirements for G-023.

## 2026-10-09 Wider Core references and complete native domain

The standard-library-only Core references now model snapshot captures, shared
cells, copied ordinary arguments, taken inout owners, unpublished results and
ordered resource cleanup, `implemented`. Their bounded domains contain 57 capture
cases and 14 ownership-delivery cases. The delivery cases include failing `try`,
panic, ordinary return, structural close failures and abandoned block or builtin
results. Each case compares stdout and typed primary and suppressed failures
with actual tree, VM and native-enabled VM execution, `tested`. Native-enabled
VM execution here permits regional fallback and is not complete-native evidence.

The mutating-iteration reference admits limits zero through three with ordinary
and failing cleanup helpers. Its checked fixtures mutate the taken binder before
a leaf-call refusal, then independently require that binder and every remaining
list owner to close in order. All eight profiles compare against the three
backends, including host-entry, source-call and cleanup-helper depth identities,
`tested`. The initial native-enabled run exposed an ordinary production
regression: preserved-register transfer seated a moving result and then cleared
its source. A self Store lost its linear owner's preservation, so native handback
published Uninit before a legitimate unwind. Transfer now consumes inputs before
seating the result. Eighteen self and distinct scalar, counted and linear move
controls and seven overlapping producer controls retain independent expectations.
Seven corresponding verifier-admitted producers also permit their following
scalar-loop native region. Copy and Borrow preservation remain distinct; TaskJoin
and ordered writeback handling retain their existing rules. This discovered
regression is not an isolated deliberate mutation.

A separate finite scheduler reference enumerates legal high-level task steps,
rendezvous blocking and wakeups, shielded cleanup, nested join and retirement.
Depth and cleanup fixtures use FIFO and seeds 1, 7, 41 and 97 on both VM backends:
four depth/cleanup profiles and four panic/close-failure profiles, 80 actual runs,
`tested`. A finite waiting loop creates competing runnable tasks. The adapter
records the actual selected queue index; SimulationDriver's ordinary recording
contains task ids instead. FIFO selects the front, and the admitted seeded
population includes a non-front choice. Production observations must belong to
the reference's legal terminal set. The reference checks that all started tasks
retire, owners close and waits clear. Production evidence is structured return
and the exact cleanup/failure observations; it does not inspect every internal
task slot. This is a projection of the named protocols, not an instruction-level
scheduler model or a general quiescence proof.

The complete-native reference exhausts Int endpoints and -2 through 2, and eleven
finite Float values containing both signed zeros, positive and negative
subnormals, minimum normal magnitudes, 0.5, 1 and both maximum magnitudes.
Int covers five binary arithmetic operations, six comparisons and negation.
Float covers addition, subtraction, multiplication, division, six comparisons
and negation. Independent Int answers use wider integer arithmetic; Float answers
use finite IEEE operations, reject non-finite results and compare result bits.
The control domain adds Boolean operations, two typed selections, five Int
immediates, bounded while and break/continue loops, nested calls, skipped and
executed division failures, and Unit equality. All 2,521 cases require complete
native admission and direct native results or typed traps at the owning body and
instruction, `tested`. Three additional profiles pin host-entry refusal, nested
source-call refusal and successful admission at depth zero, one and two.
Incomplete native exits cannot pass these comparisons. Floating remainder has
no native lowering and is explicitly refused outside this domain; the resource
fixture's root is separately refused. These finite checks are translation
validation for this named domain, not a proof for arbitrary native code.

Optimized scalar arguments can use flat Borrow loads. Direct-call candidate
selection now admits those only when both registers are declared scalar, while
existing pointwise representation validation and lowering guards remain active.
Opaque and cell candidates are refused, as is a known Float producer preceding
an Int-annotated borrow even when the source later receives Int. Complete nested
calls independently pass the return, arithmetic-trap and depth controls.

The Unit domain found a second producer discrepancy: explicit `()` emitted a
physical empty heap tuple although its typed result promised Unit. The tree and
source-bytecode producers now select existing Value::unit and Op::Unit.
Checked literal/empty-block equality returns true across all three backends;
direct native Unit return and equality pass. Constructed legacy Tuple with zero
fields remains a counted, non-scalar value: actual VM execution returns an empty
Value::Tuple, and an added Unit result annotation is refused. The pointwise guard
was not broadened to relabel that physical value.

Failure metadata now also declares a HostEntry Cleanup capability when a body
has declared Linear parameters, `implemented`. Raw root arguments can require
cleanup after depth refusal before any instruction; this entry has no source
span or PC. Source-call cleanup keeps its source continuation. Metadata validation
requires the exact entry capability, unique kinds and Boundary phases and refuses
missing, duplicate, source-origin, signal-phase and unowned entry claims,
`tested`. The consumer must observe actual owned obligations and cleanup outcomes;
an entry capability alone is not execution coverage.

The combined writing selection passes 108 tests, including the new references,
depth profiles, metadata refusals, Unit and native transfer controls. Earlier
fixture syntax, reference-continuation and admission failures remain diagnostic
history; they do not establish a frozen revision's acceptance. The immutable
source and WIR/native stages and their failed receipts remain retained. This
stage still needs its frozen commit tier, isolated wrong transformations for
the remaining ladder levels, independent cumulative review and final integration.
No nightly or sanitizer evidence, general translation proof or held-row claim
is supplied by these results.

The first frozen commit tier stopped at Clippy's needless-range-loop refusal in
the independent mutating-iteration reference. The corrected reference iterates
its existing mutable element holes directly; taking and restoring owners and
all independent expectations remain unchanged. That failed manifest is retained
and supplies no test-tier credit.

The replacement tier stopped at two capture-reference Clippy refusals before
testing: a fixed single slot used Vec, and a mathematically erased return term
was written as multiplication by zero. The reference now uses an array and
returns its already-copied argument value directly after restoring the taken
caller owner. Fixture programs and independent expected observations are unchanged.
That second failed manifest is retained separately.

The next tier retained a third Clippy refusal for a leftover unused local; no
tests ran. After that correction, the frozen library selection passed 437 of
438 tests in 357.08 seconds. The existing native-trap handback control stopped
at its physical dispatch expectation: the admitted relay reached its division
trap in one dispatch, where the control expected two. Its later VM frame and
plan assertions were not reached, so this failed tier does not certify them.
The ordinary large-frame control passed in that run; no individual baseline
duration is claimed. The following complete integration selection was not run.

An owning native continuation control separately confirms complete direct
relay/divide admission, one charged child entry, fuel exhaustion at the child's
entry, and resumed division failure without a repeated admission charge. Both
paths retain the exact relay/divide continuation, original call and resume PCs,
the division instruction and depth ownership retired to zero, `tested`.

The Core delivery reference's failing-inout case covers abnormal callee cleanup,
not a host-invalidated ordinary return destination. The existing VM plan control
uses the legal `guest_depth_vm/return-delivery-01.wzi` fixture, dispatches its
callee, then invalidates the caller's list through the host before publication.
That runtime boundary remains separate from the reference's admitted cases;
neither a guest alias nor a failed publication is inferred from callee cleanup.

## 2026-10-09 Suspension observations and isolated controls

Independent review found an evidence gap in the first suspension fixture: its
helper only sent a value. A machine could lose that helper after the rendezvous
and still match the old close output. This was a reference-observation gap, not
an observed production defect. The helper now records its post-send completion
after a finite loop, and close brackets its receive with events. The finite
reference requires helper completion before close completion and all started
tasks retired with no owners or waits left at its terminal states.

The production adapter retains the complete runnable queue and selected task
index at the actual driver choice, with its event number and the active cleanup
actor's identity. In each panic/close-failure variant, both VM backends observe
receive and join choices with that actor absent from the queue. Distinct receive
and join events, both receive markers and the helper-before-close trace are
checked. The unchanged typed primary and suppressed failure comparisons still
apply. These output, queue and return facts certify the named bounded protocol;
they do not inspect private task slots or establish a general scheduler proof.

Isolated WIR and memory controls use the reviewed immutable 92e40b06 baseline.
Their unchanged tests pass before mutation. Emitting Float addition for Int
addition is refused by the pointwise WIR operand rule before and after
optimization. Changing an Int literal during release insertion is refused at
the actual insertion-relation publication boundary. Separate targets, exact
source revisions, patches, commands and terminal logs are retained externally.

The immutable 1c51c0e3 baseline separately passes the capture and mutating-depth
comparisons. A wrong Int-literal producer is detected by the independent capture
reference's unchanged output. Reversing native preservation's consume/seat order
is caught by the unchanged mutated-inout depth control at native handback. Its
earlier failed edit attempt left the isolated source unchanged and provides no
mutation evidence; the corrected experiment changes only native preservation.
The discovered original transfer defect remains ordinary regression evidence.
The same immutable baseline passes the depth and finite arithmetic controls.
Eliding the source leaf-call boundary incorrectly succeeds at limit two and
changes cleanup order; the unchanged independent depth reference detects both.
Lowering Int addition as checked subtraction returns zero for MIN plus MIN
instead of the independently required addition-overflow trap; complete native
admission remains mandatory and that comparison detects the wrong translation.
The seven original ladder levels now have their isolated controls. The unresolved
combined tier remains pending; none of these results declares G-023 held.

The corrected suspension stage's full Core and depth selection passes 22 tests,
including its actual queue/completion observations; Clippy passes. The default
all-tests selection would replay the retained coverage-owned physical dispatch
failure on this fixed base. The integrator must close that control and pass the
complete combined tier. The original failed receipts and the independent review
finding remain retained beside this subsequent correction.

The immutable 76d88eb5 baseline passes the corrected suspension comparison before
two additional isolated compiler mutations. Removing both scope instructions
from close reaches the VM's enclosing-scope assertion before the new observation;
that result supplies no join-observer sensitivity. Preserving ScopeEnter while
omitting close's ScopeExit instead reaches actual execution: FIFO VM output has
both receive markers and close completion, but lacks helper completion and join
parking. The unchanged independent terminal-observation comparison rejects it,
`tested`. Its recorded receive choice has cleanup actor 1 absent from the actual
runnable queue; no join choice is observed. This demonstrates sensitivity to that
specific lost join, not arbitrary scheduler corruption. Both exact compiler
patches, the passing baseline and raw failed runs remain retained externally;
production code, metadata and independent expectations were unchanged.

## 2026-10-09 Native entries, representations and abnormal publication

The native consumer corrections pass the unchanged native agreement selection,
including both corpus controls, and the complete finite translation selection,
`tested`. Their source-bound terminal receipt retains the actual executable
hashes, raw streams, commands, all 2,012 compiler and guest source bindings and
all 1,182 corpus inputs. This qualifies the named source and controls. Corpus
agreement uses regional native-enabled execution and permits VM continuation;
it does not demonstrate complete native admission for every corpus program.
The separately named finite translation controls require complete admission.
No general translation proof, refreshed sanitizer evidence, scale result or
held-row declaration follows from this stage.

### Native computation entries and continuation dispatch

A scalar-Borrow improvement exposed a redundant caller region containing a
native call followed by unsupported interpolation. The observed transition was
one region start, one export and one VM fallback where the unchanged schema
control required none. The direct callee remained useful. Fresh Fn and
Dictionary caller entries now require an immediately supported continuation;
this preserves direct callee admission instead of hiding fallback counters.
That first correction then refused an unchanged acyclic match control before
execution. Its actual supported control-flow graph contained useful arithmetic
and selection before an unsupported continuation, so the immediate-call rule
alone was insufficient.

The general supported-graph entry mechanism walks reachable native computation
components back to their frontiers. Constant and local Copy/Move staging alone
does not create a fresh region. Flat Local Borrow is a computation anchor because
its alias and owner handoff have an observable boundary. Component entry union
requires a known capture preload layout, including Some([]); an unknown layout
and cell prefixes retain their previous admission boundary. Existing direct,
complete, closure, cycle and Spawn admission remains distinct from these added
frontiers. Body-end successors are terminal edges, not instruction nodes;
entry graph traversal filters them. Owning native compilation and public
verifier controls pin accepted body-end metadata and refused out-of-range
metadata, without claiming executable native Jump-to-end support.

An already-supported Fn or Dictionary call with no writebacks also needs its
own internal resume dispatch point. Adding that point fixes a manually seated
continuation without making it a fresh region entry. A separate computation
anchor covers a nonempty canonical set of ByValue Counted callee parameters
only when every corresponding checked call-window index names an exact
ByValue Counted caller parameter. It uses the original Program::call_params
contract, including dictionary erasure. This is eligibility evidence; current
runtime tag, owner, fuel and depth guards still decide execution. Unchanged
Copy/Move local staging negatives remain refused. Mixed and multiple parameters,
a single mismatch, dictionary erasure, moved opaque owners, zero/low fuel and
depth refusal are pinned by owning controls. No name, literal or count threshold
selects these regions.

### Enum and tree representation premises

The labelled corpus diagnostic found an owned tree passed to ListPush being
classified as though every owned value had an object-table handle. Compact-task
classification now consults a handle only when one exists. The existing generic
owned-tree transfer stays available, and pre-consumption refusal preserves the
list, value and writeback source. Its actual typed-empty-list and tree controls
pin both successful transfer and atomic fallback.

The same diagnostic found payload-bearing VariantRef being lowered as an enum
value with zero fields. VM semantics distinguish a payload-free Value::Enum
from a payload-bearing Value::VariantCtor. Program now carries private canonical
enum variant arities produced from the checked World. Compilation checks the
complete table against that source before and after optimization; bytecode
validation checks declared enum/variant indices and variant-call arity. Native
admission consumes that premise: a known nullary reference retains enum-value
lowering, while a constructor or unknown reference continues honestly on the
VM. There is no unknown-to-zero inference. The synthetic wrapped-chain control
supplies its exact nullary premise and retains its original assertions.

The function-value and sort divergences share that constructor representation
cause; no independent sort or function-value semantics was changed. Owning
controls retain nullary success, payload and unknown fallback, malformed known
indices and arities, and source-derived premise checks. There is no existing
Program byte/weight estimator or serializer for this new nested pool: checked
program cache accounting owns checked handles/modules, and portable lowering
consumes Program. That bounded source audit supplies no general accounting
claim and introduces no new accounting surface.

### Ordinary writeback and abnormal cleanup

The inout divergence lost an initialized parameter at native handback. Normal
return and resumable continuation publication now retain initialized InOut
values even when ordinary scalar liveness no longer needs them. Terminal panic,
resource refusal, cancellation, termination and primitive traps still never
write back InOut, as specified by the resources chapter. The unchanged trap
controls retain owned cleanup while excluding InOut-only scalar copy-out.

The next full qualification at native source 38e6658a failed after 543.85 seconds:
16 of 17 agreement controls passed, while the runtime corpus reported two
remaining divergences. Translation was not executed in that failed command.
The failed mutating-turn fixture closed only its first owner before a host
panic because terminal native spill omitted an index needed by the active
vacancy cleanup plan. Terminal spill now uses a separate mask: preserved owners
plus initialized Index, Key and Slice operands from that exact instruction's
unwind plan. It walks mixed paths directly, ignores Field steps and clearly
refuses missing, out-of-range, moved or uninitialized applicable dependencies.
An initialized unrelated scalar remains excluded. Ordinary publication masks
and abnormal no-writeback rules stay separate.

The corrected unchanged fixture produces both close events in order and the
same typed division failure on plain and native-enabled VM. Its actual compiled
trap is body 1, PC 17, entry 16, unwind plan 37, with vacancy Local(0), path 5,
Index(7). The owning export control observes Int(0) in register 7 and the typed
trap at that body/PC. This is a specific active-plan publication control, not a
proof of arbitrary scheduler or ownership behaviour.

### Task result shape and retained qualification

The second divergence returned String from a task whose compact handle promised
a scalar. Scalar captures do not imply a scalar result. ScalarClosurePlan now
copies exactly Body.result_scalar and carries that immutable premise with the
destination through NativeSpawnDestination. Both direct start_task and deferred
VM publication consume the same descriptor. Unknown results use the existing
heap handle; Int, Float, Bool and Unit retain compact handles when allocation
elision is enabled, and materialized allocation uses heap handles. Child-root
admission precedes consuming the closure or publishing any handle. The extern
wrapper and controls share one safe start_task operation; its existing pointer
validation remains the only unsafe conversion. No VM execution or helper ABI
change was needed.

The unchanged concurrency example now has identical full output and outcomes
on both VM configurations, with an observed Spawn-specific transition. Owning
handle controls cover every declared scalar kind, unknown and materialized
results, direct/deferred descriptor publication, depth refusal with no
publication, and cancellation with permit retirement. The unchanged continuation
selection supplies actual deferred Spawn refusal, typed primary/suppressed
ResourceLimit, suspension/resume, child failure, cancellation and trap cleanup.
These observations qualify the named paths; they do not infer task quiescence
from ordinary output alone.

The first new remaining-control build failed on a private verifier reference
and an incorrect Rust string constructor; no tests executed. That failed raw
receipt is retained. Removing the out-of-scope verifier test and using the
existing guest string constructor corrected the controls. Four focused controls
then passed. The final corrected focused group passes 102 tests, including the
new direct refusal/cancellation control and unchanged continuation/helper,
InOut, ListPush, entry, counted-boundary and direct-call controls.

The corrected full command passes in 537.68 seconds: call-depth oracle 3/3,
guest-depth boundaries 6/6, native agreement 17/17 in 492.79 seconds and native
translation 4/4 in 0.89 seconds. Both corpus controls pass with 1,172 sources,
734 admitted programs, 20 module groups, and 556 programs actually run on both
tiers; 178 have no main. The corpus retains 12 syntax, 399 checker and 27 module
group refusals. The named finite translation domain remains the previously
recorded 2,521 cases, with explicit incomplete-body and Float remainder refusal;
regional fallback is never counted as complete validation. Postflight verifies
all frozen source, input and diff hashes unchanged. Historical failed tiers,
isolated diagnostics and restored temporary instrumentation remain separate
from this corrected pass. The touched commit tier and independent combined
integration remain required before this stage reaches main.

## 2026-10-10 Retained caller ownership and native qualification

Native source `4d4f1727` admits an already-supported zero-writeback Fn or
Dictionary call from retained cleanup work when its immediate continuation is
unsupported. The existing ownership analysis must identify an actual Linear
drop in the canonical after-dispatch Scope plan, outside the checked transferred
argument window. A PendingCall contributes only its validated resume Scope;
pending operands, delivery obligations, vacancies and transferred arguments are
not admission evidence. Runtime tags, ownership, fuel and depth still decide
execution. Owning controls cover both callees, missing or mismatched premises,
zero and low fuel, depth refusal and opaque-owner handback.

The isolated six-control trace identified useful computation islands after
unsupported operations. The implementation transition assertions now retain
the observed totals two, four and two in the borrowed-list trap, guarded copy
and InOut release controls. Typed outcomes, guard sensitivity, five yields,
copy-on-write observations and the exact twenty release-helper calls remain
unchanged. These are regional execution controls, not a performance result or
complete-native admission. The projection observer now suppresses only its
computed flat Move Store predecessor once, in test setup, so it observes the
original Copy with an actual NativeGuestStruct owner, one retain and zero
copies. VM execution and fuel semantics are unchanged.

The coverage owner transferred two narrow handback-test corrections. The trap
control preserves its bounded loop and strengthens logical fuel, depth,
physical frame seating, original call metadata, typed failure location and
cleanup observations instead of equating physical dispatch steps with chain
length. The synthetic terminal-panic rewrite now preserves its source site and
all other metadata while changing the existing Panic probe from Boundary to
Signal. It verifies the resolved builtin, absence of ResourceLimit at that PC,
exact source origin and complete metadata equality after that one phase change.
The verifier and all execution assertions remain active.

The failed stages remain separate evidence. The earlier touched tier at native
`5e7c57da` had six failures; its isolated observation and restoration records
bound the reviewed repairs. The first unchanged relay handback then failed its
old physical-step equality. A new owning control initially inspected its
opaque root after destructive retirement; correcting only that control to
export first and retire transferred permits innermost-first preserves the
ownership boundary. It pins depth one before retiring the external root once,
then depth zero; refused ownership contributes no permit. The next touched
suite passed 497 of 498 controls and correctly refused the synthetic Panic
rewrite at body 1, PC 17 because its probe still declared Boundary. The exact
owner-transferred phase correction passed that unchanged control before the
final touched tier. None of these failed runs is a qualification pass.

The final source-bound touched tier passes in 433.37 seconds: format, Clippy,
498 unit controls in 390.86 seconds and seven documentation integration
executables. The unchanged four-executable native qualification then passes
in 480.84 seconds: call-depth oracle 3/3, guest-depth boundaries 6/6, native
agreement 17/17 in 463.65 seconds and finite translation 4/4 in 1.07 seconds.
Both corpus controls pass with 1,172 sources, 734 admitted programs including
20 module groups, and 556 programs run on both tiers; 178 have no main.
The retained refusals are 12 syntax, 399 checker and 27 module-group cases.
Postflight verifies all 2,012 compiled and guest source bindings, all 1,182
input bindings and the author diff unchanged, and records the four executed
binary hashes. Full streams, commands, source copies, failed dispositions and
terminal receipts are retained under
`build/overseer-m1-20261009/delivery/reports/semantic-validation/native-caller-entry-repair/consolidated-correctness/touched-minimal`
and its sibling `touched-six-observation`.

This is implemented and tested evidence for the named ownership and execution
paths. Corpus native-enabled execution permits regional VM fallback; complete
native validation remains the named 2,521-case finite domain with explicit
incomplete-body and Float remainder refusal. No nightly, scale, sanitizer,
Miri, soak, general quiescence or owner-declaration result follows. Independent
cumulative review and combined integration qualification remain required.

## 2026-10-24 Current coverage and a rerun source-level control

The five metamorphic relations of
[`tests/metamorphic.rs`](../../crates/wizc/tests/metamorphic.rs) rename a bound name,
reorder independent pieces, inline a pure `let` read once, extract a run of statements into
a function and add a dead branch. Each rewrites 60 generated programs for each of the 12
seeds of the backend differential (1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144 and 233), 720
per relation, and requires every program and its rewrite to print the same, panic with the
same message and exit the same on the tree walker, on the VM and on the VM with native
code. Each test also counts its 1,440 native-enabled runs as wholly compiled, regional or
VM-only and fails when the wholly compiled ones fall below its floor of 45 to 51. A sixth
test, `a_rewrite_that_changes_meaning_is_reported_on_a_smaller_program`, holds the failure
path. All six passed in the merge tier at `3b2fea43`, with every other oracle test
(`tested`, Windows 11).

The source-level control of the
[2026-10-09 isolated controls](#2026-10-09-suspension-observations-and-isolated-controls)
kept only its receipt; its patch, log and result were not retained. It was rerun on
2026-10-24 in an isolated copy of `c9ea74f2`, whose production source equals `main` at
`fd9b24fa`, beside a second source-level control. The unchanged copy passed both catching
tests first.

- **Wrong token publication.** The lexer published its `Eof` token one byte past the end
  of the source. The unchanged
  `eof_and_scalar_token_have_exact_work_and_record_costs` failed with exit 101 on the
  debug-mode lossless lexer invariant (`tested`).
- **Live dead branch.** Lowering from syntax to the AST turned the condition of an
  `if false` with no `else` into `true`. The unchanged `adding_a_dead_branch_changes_nothing`
  failed with exit 101 on all 12 seeds at their first case. The backend differential on
  the same mutated copy passed: the tree walker, the VM and the native tier share the
  defect, and the failing reports show the three agreeing on the wrong output. Only the
  relation, which compares each backend with itself, exposed it (`tested`).

No production pass or test was weakened. The patches, the unchanged and mutated logs and
their sha256 sums are retained in the
[source-control artifacts](artifacts/source-controls-2026-10-24/README.md). These controls
show that the named tests fail on these two wrong transformations; they do not measure what
share of source-level mistakes the oracles would catch, and the other ladder levels'
controls still bind their October baselines. G-023 is not declared held by this record.

G-023's evidence at `80cf76c` is in the [declaration](milestone-declarations-2026-10-29.md).
