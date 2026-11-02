# Native integer-list iteration costs, 2026-10-11

Two read operations reconstructed a guest list while iterating a compact native integer
list. Reading its length and copying one element now read its current scalar storage.
The repair is `tested` on the exact 32- and 64-element list-to-set programs below. It
changes neither the iteration ownership rules nor native-body admission. These counters
do not establish an elapsed-time or general native-performance result.

## Programs and observed costs

The retained programs insert every distinct input integer into a set and print its
cardinality. Their expected answers are independently 32 and 64. The exact sources are
[`list_to_set32.wzi`](../../crates/wizc/tests/fixtures/embedded/programs/native_fallback_cost/list_to_set32.wzi)
and
[`list_to_set64_keeps_readonly_native_iteration_without_cow-01.wzi`](../../crates/wizc/tests/fixtures/embedded/programs/native_fallback_cost/list_to_set64_keeps_readonly_native_iteration_without_cow-01.wzi).
Their SHA-256 digests are respectively
`ae683794d2d3ca44eea619c8692525cdf123293db5f7c1fad4a6ffafb854e413`
and `dad646d60fc1de65abcd45a8e48788f641d5b35bd311c5b95ba27bc8f93bb42c`.
These committed fixtures use canonical LF line endings. The original CRLF programs
remain retained with SHA-256 digests
`45c9304970f25ecb420cf3b68e7cd05f3f321bc667c8cf5379c0a6cb73d3efd3`
and `12a0c0bcc2e60d39a88b309ea14648a7dd432c73d02a34b0fb23c2dfb4ab47b1`.

The [integration test](../../crates/wizc/tests/native_fallback_cost.rs) runs each backend
on a fresh OS thread, then runs a second activation on that thread. Each result below
holds for both activations. Preparatory frontend, WIR and native compilation precede
the counter reset. The VM launcher also lowers WIR inside its activation; native
execution reuses the supplied program. These are guest-heap counters over that launcher
interval, not host allocation totals or CLI startup and JIT timings. Fresh-thread
execution is not fresh-process execution.

| Program | Backend | COW events before / after | Guest allocations before / after | Retains before / after |
| --- | --- | --- | --- | --- |
| 32 elements | VM | 0 / 0 | 4 / 4 | 35 / 35 |
| 32 elements | Native with VM fallback | 33 / 0 | 37 / 4 | 35 / 2 |
| 64 elements | VM | 0 / 0 | 4 / 4 | 67 / 67 |
| 64 elements | Native with VM fallback | 65 / 0 | 69 / 4 | 67 / 2 |

All activations printed the expected cardinality followed by a newline, returned guest
code 0, produced empty stderr and ended with live, deferred and pooled guest counts at 0.
Native region starts, exports and VM fallbacks each remained 34 for the smaller program
and 66 for the larger. The `distinct` function still lacks complete native-body admission
and entry-region admission at instruction 0. Native-enabled execution here includes
actual native continuations and VM execution.

These are guest runtime counters. They do not count every host allocation or measure
wall-clock speed. In particular, a COW event alone does not show that N initialized guest
slots were copied: the compact representation's guest backing may lag its current scalar
values. The old conversion separately reconstructed those current values into
`Vec<Value>` and invoked the checked guest-storage COW boundary after cloning an owner.

## Cause and repair

The 32-element operation control retains an actual compact native owner with an active
frame base of 14. It attributes one conversion to `IterLen` at body 0, instruction 5 and
32 conversions to copying `IterElem` at body 0, instruction 7. Each operation's isolated
window recorded one retain, one guest allocation and one COW event before the repair.
Each window records zero for all three afterward. The control continues through the
root's completion and checks its complete output; a callee return alone cannot pass it.

The two dispatch arms in [vm/exec.rs](../../crates/wizc/src/vm/exec.rs) resolve absolute
borrowed-slot chains and read `NativeIntList::values()` directly when the resolved owner
is a compact native integer list. They use the established read path for other
representations. The copying read returns an integer value and adds no retained list
owner. The consuming `Move` arm is unchanged.

Local controls cover direct owners and absolute borrowed chains across nonzero frame
bases, an empty length, a final element, current native mutations, and unique/shared
mutation after a scalar read. They check both native and subsequently materialized alias
contents. A projected `BorrowedPlace` keeps its established fallback.

## Boundaries that still materialize

A separate scalar import probe whose borrowed owner is outside the active frame still
records one retain, one allocation and one COW event. The probe checks that the owner
and borrow remain valid. It is outside the repaired iterator reads.

An independently constructed owning-list WIR control passes the full verifier with the
existing failure metadata before executing consuming `IterElem Move`. Unique
materialization records zero COW events and allocations; shared materialization records
one of each. Both return 22 and leave `[11, Unit, 33]` in the owned direct list. The
retained alias stays `[11, 22, 33]`, including after guest materialization. Ordinary
integer-list source loops copy; this is an opcode and representation control, not a new
source-level consuming loop.

The governing rules remain [ADR-0106](../decisions/0106-mutating-iteration-is-an-exclusive-element-projection.md),
[ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)
and [ADR-0145](../decisions/0145-wir-m-states-every-move.md). There is no new native Set
implementation, source syntax, configuration or expanded admission in this repair.

## Retained evidence and qualification

The original task base is `cd6a402c59588116f91f12cf93315cf4dac49275`. Its four-path contract
has SHA-256 `b3aeb2424d296379256f2949eac718a6b13655e7f00d0f5d48b4ef165c281f86`.
Evidence is retained under `build/m1-20261010/reports/native-cost/`:

| Record | What it retains |
| --- | --- |
| `prefixed-fixtures-v2/result.json` | Failing zero-COW expectations with the actual 33/65 events |
| `prefixed-operations-v3/result.json` and `before-repair-attribution.json` | The 33 isolated pre-repair operation windows |
| `before-after.json` | Every before/after fixture row and the original failed-control dispositions |
| `final-source-binding-v2.json` | The pre-normalization files and 2,137 compiler/benchmark inputs |
| `canonical-stage/source-binding.json` | Exactly two CRLF-to-LF changes among those inputs, with original bytes retained |
| `canonical-stage/probe-binding.json` | Actual lexer, parser and formatter agreement for both original/canonical pairs |
| `production-input-applicability.json` | Exact production-byte agreement between detailed diagnostics and final checks |
| `commit-tier-official/manifest.json` | The original failed Clippy invocation; its failure remains recorded |
| `continuation-official/manifest.json` | The later canonical-fixture failure; prior passing controls remain retained |
| `canonical-stage/qualification-plan.json` | Fresh affected checks, remaining targets and applicability of unaffected prior passes |
| `canonical-stage/qualification-results.json` | The five successful qualification commands and their original logs |
| `canonical-stage/qualification-target-outcomes.json` | 27 retained and 47 fresh integration targets, with existing ignored controls |
| `canonical-stage/final-commit-applicability.json` | All 2,137 tested, reviewed and committed input hashes, exact four-path scope and preserved failures |
| `../source/native-canonical-clean-commit-review-binding.json` | Independent review of committed source, qualification and historical boundaries |

`before-after.json` has SHA-256
`f597caf1430247a27bb2671d44a62ae896c0829fb4e33e150e78850afe8dec47`.
It names the original pre-print-removal final-source binding. The later binding has
SHA-256 `f38159b98edb4e3d245edfa5b586aa8c2f506fd42d7bd36a7f6f313ba097d50d`;
the production portions are unchanged. Four diagnostic prints in unit tests were removed
after Clippy refused them, with no lint exception. Earlier controls with incorrect
admission or stepping assumptions remain failed and are distinguished from the actual
cost-defect witnesses.

The original contract required byte-for-byte fixture promotion. That clause remains
unmet: the existing fixture check requires LF, and its failed invocation remains failed.
A separate qualification stage at the same base and four-path scope, contract SHA-256
`aefcf4423662b980213800ed826e91f2fbe0cd56e7af1a8fba340ad765ab8989`,
permits exactly fifteen CRLF-to-LF translations in each fixture. Production Rust,
assertions and formatter policy are unchanged. Actual lexer/parser/formatter probes
check 131 equal token kinds and normalized texts per pair, clean diagnostics and equal
canonical formatting. The clean producer commit is `fe22bb708b2c1f75e73dd4fd71b69b36a28e665f`.
Its five qualification commands pass. Fresh affected operation, cost and fixture-policy
checks combine with retained unaffected checks and the remaining targets: 74 integration
targets and 2,223 library controls are covered. The custom `native_main_thread` executable
is recorded separately as a successful process, without an invented assertion count.
Existing ignored nightly and soak controls stay ignored. No earlier failed invocation
is relabeled as a passing full suite. Combined merge qualification remains separate. Historical large-program comparisons keep their original
revision and compiler identities. This repair supplies bounded program evidence for
G-023 and G-110; it neither qualifies general native performance nor declares a roadmap
row or M1 held.

The final committed binding has SHA-256
`0a40534ac6e5e70f10fa30a81ae7477f21495109d81cbd20eb250c9afcf10986`.
The independent committed review has SHA-256
`5b901d52a685f0b44abb47bdadf48bceb38c0878d20c64ca1556f345fb382007`.
